# gitaverse-app-signing parity

Port of `packages/application/src/signing` (rust-port-plan.md §2, §6; TS module M-21): signing status, GPG key listing and generation, SSH public keys of `~/.ssh`, the `signing.configure` command with its custom undo/redo, allowed signers files and verification badges (F-049, F-050, F-054). Status: **ported** (wave 4, 2026-10-26).

Every TS case is ported (one row of an `it.each` is one case; each `fc.assert` property is one proptest), except the single row waived below. Real-git cases run with the other tests (`cargo test -p gitaverse-app-signing`). Those that need `gpg` or `ssh-keygen` print `skipped: ...` and return when the tool is missing, as TS `skipUnlessTool` / `describe.skipIf` do.

| TS test file                   | TS call sites | TS cases                                                                          | Rust tests                                                         | Rust cases | Status               |
| ------------------------------ | ------------- | --------------------------------------------------------------------------------- | ------------------------------------------------------------------ | ---------- | -------------------- |
| `allowed-signers.prop.test.ts` | 3             | 3 (3 properties)                                                                  | `src/allowed_signers_tests.rs` (3 proptests)                       | 3          | Ported               |
| `allowed-signers.test.ts`      | 19            | 33 (`parsePublicKey` rejects 7 rows, `validatePrincipal` accepts 3 and rejects 7) | `src/allowed_signers_tests.rs` (19)                                | 33         | Ported               |
| `configure.test.ts`            | 14            | 14                                                                                | `tests/configure.rs` (14)                                          | 14         | Ported               |
| `paths.test.ts`                | 5             | 17 (`isAbsoluteNative` 4 + 5 rows, `parentDir` 6 rows)                            | `src/paths.rs` (4; the two `isAbsoluteNative` tables are one test) | 17         | Ported               |
| `service.test.ts`              | 48            | 70 (invalid configs 8 rows, bad key specs 9 rows, verify statuses 8 rows)         | `tests/service.rs` (48)                                            | 69         | Ported, 1 row waived |
| `signing.int.test.ts`          | 8             | 8                                                                                 | `tests/signing_int.rs` (8, real git, gpg, ssh-keygen)              | 8          | Ported               |
| `ssh-keys.test.ts`             | 9             | 9                                                                                 | `src/ssh_keys_tests.rs` (9)                                        | 9          | Ported               |
| **Total**                      | **106**       | **154**                                                                           | **105**                                                            | **153**    |                      |

Rust-only tests (no TS counterpart), 24:

- `src/allowed_signers_tests.rs` (2): the hand-written matcher of the TS regexes against their whitespace corner cases; `split_lines` keeps a lone `\r` like `split(/\r\n|\n/)`.
- `src/ssh_keys_tests.rs` (2): a `Timeout` while reading stops the walk; a failing `stat` skips the file; each key names the private key next to its `.pub` (Rust addition, F-141).
- `src/ssh_key_files_tests.rs` (10): `inspect_ssh_key_files` (Rust addition, F-141, `signing.inspectSshKeyFiles`): every kind of file, the files next to each half, the same-key check on OpenSSH containers (none for PEM keys), `~/` expansion on Unix and Windows, read failures and cancellation, no content in the result, and the base64 and container readers.
- `tests/signing_int.rs` (1): a real `ssh-keygen` pair through `inspect_ssh_key_files` and the key list's private key.
- `src/types.rs` (3): `SigningConfig`, `SigningConfigureOutcome`, `SigningStatus` and `SshPublicKey` serialise as the TS JSON (unknown fields dropped, `null` previous values, the outcome read back from TS key order).
- `src/text.rs` (1): JavaScript `\s`, `trim`, UTF-16 length and sort order.
- `src/service.rs` (1): the hand-written forms of the service's regexes (`isHex`, `isTrue`, e-mail, `keyMatches`, spec checks).
- `tests/configure.rs` (2): undo writes the previous values in preset order (deviation 3); the commands fixture's fake session answers config reads for its own repository (deviation 2).
- `tests/service.rs` (2): `status` propagates a failing `stat` of the allowed signers file; a bare repository resolves a relative allowed signers file against the git dir (`worktree ?? gitDir`).

Some ported tests also check a little more than TS, marked "Not in TS" in place: the warning of an uncreatable default file names the path and a failed write warns too; `parse_signing_config` accepts a valid config and applies the text rules; with an executor, a session that is not a `RepositorySession` answers `Unsupported`.

Crate totals: 129 tests (54 unit, 75 integration, of which 9 real-git). Line coverage with the real-git tests: 98.4% (gate 90%, rust-coding-standards.md §13.1).

## Waived parts of cases

Allowed reasons only (rust-coding-standards.md §6); the rest of each case is ported.

| TS case                                           | Waived part                                        | Reason                                                                |
| ------------------------------------------------- | -------------------------------------------------- | --------------------------------------------------------------------- |
| `service.test.ts` "rejects %s before calling gpg" | the "fractional expiry" row (`expiresInDays: 1.5`) | unrepresentable: `GpgKeySpec::expires_in_days` is a `u32` in the port |

The `service.test.ts` "rejects %s with InvalidArgument and writes nothing" rows whose value cannot be a `SigningConfig` (`format: 'x509'`, `scope: 'system'`, `signCommits: 'yes'`) are not waived: they run against `parse_signing_config`, where JSON enters, and the command executor checks the same shape when it deserialises journaled params.

## Fixtures

| TS fixture                                                        | Rust home                                                                                                       | Status |
| ----------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- | ------ |
| `__fixtures__/fake-config.ts` (`FakeConfig`, `sessionOf`, `info`) | `tests/support/mod.rs` (`FakeConfig`, `session_of`, `StubSession`, `info`)                                      | Ported |
| `__fixtures__/shell-gpg.ts` (`shellGpg`)                          | `tests/signing_int.rs` (`ShellGpg`)                                                                             | Ported |
| `scriptedPort<GpgPort>('gpg')`, `{ commit, verify }` mocks        | `tests/support/mod.rs` (`ScriptedGpg`, `ScriptedCommit`, `gitaverse_testing::scripted_port!`)                   | Ported |
| `ctxOf` (handler context over the fake config)                    | `tests/support/mod.rs` (`HandlerRig`)                                                                           | Ported |
| a mocked `executor.run`                                           | `tests/support/mod.rs` (`ExecutorRig`: the real pipeline over a fake repository whose config is a `FakeConfig`) | Ported |

The int tests use `gitaverse_application_testing::commands::{open_real_session, file_document_store}` in place of the TS root `createTestSession`/`realGitEngineFactory` and `commands/__fixtures__/file-store.ts`.

## Deviations from TypeScript

1. **`SigningSession` is a trait** (TS `Pick<RepositorySession, 'info' | 'engine'>`) with `info()`, `engine()` and `repository_session()`; `Arc<RepositorySession>` implements it. TS casts the partial session to a `RepositorySession` for `executor.run`; Rust cannot, so with an executor wired, `configure` on a session that is not a `RepositorySession` answers `Unsupported` (`signing.sessionRequired`). Without an executor any `SigningSession` works, as in TS.
2. **The executor is concrete**: `SigningServiceDeps::executor` is `Option<Arc<CommandExecutor>>` (TS `Pick<CommandExecutor, 'run'>`). The two TS executor cases mock `run`; here they run the real pipeline (`ExecutorRig`) and check the journal entry, the result mapping (`value` `()`, `journal_entry_id` equal to `op_id`), the default allowed signers file in the params and a surfaced `Cancelled`. `ExecutorRig` builds the pipeline over an engine whose config port is the seedable, recording `FakeConfig` the assertions need (seeded values per scope, the write log, injected failures); the commands harness's `FakeGit` config is a read-only read model. (That read model used to answer `NotARepository` for every call, because its scenario had another repository id than the fake; fixed in `gitaverse-application-testing` (`FAKE_REPO_ID`), see its PARITY.md. The Rust-only test `the_fake_session_answers_config_reads_for_its_own_repository` in `tests/configure.rs` guards it.)
3. **`SigningConfigureOutcome.previous/written` are `BTreeMap`s**, serialised as JSON objects sorted by key; TS keeps the preset's write order. The objects are equal as JSON. The journal stores results as `serde_json::Value`, whose maps are sorted anyway, so this is the shape that survives the round trip unchanged. `apply_preset` writes in preset order, and undo writes the restored values in preset order too (it orders the map's entries by `preset_entries` of the command's parameters, as TS writes `result.previous` in its insertion order); the order matters only when a write fails part-way. The Rust-only test `undo_writes_the_previous_values_in_preset_order` (`tests/configure.rs`) checks the write log.
4. **`AllowedSignersApi`** is a borrowing view returned by `SigningService::allowed_signers()` (TS: a property object of closures).
5. **zod to validation** (rust-coding-standards.md §13.5): the structure is serde (unknown fields ignored, as zod's default strip); the text rules (`key` up to 4096 and `program`/`allowedSignersFile` up to 1024 UTF-16 units, non-empty, no control characters, no edge whitespace) are `validate_signing_config`, used by the handler's `validate` and by `configure` before any I/O. The `details.issues` entries carry `path` and `message` as in TS; the messages for structural errors are serde's, not zod's.
6. **The status problem codes** are the enum `SigningProblemCode` and the reported format is `SigningStatusFormat` (TS string unions); their JSON is identical.
7. **`list_ssh_keys`** skips `.pub` file names that are not UTF-8 (a key path that git's config cannot name). Sorting uses JavaScript's UTF-16 order.
8. **Error helpers**: `signing_error`/`fail` take no `details`/`cause` arguments (details are attached with `with_detail` where TS passes them); message keys and fallbacks are byte-identical.
9. **Int tests keep the keyring outside `HOME`**: `ShellGpg` uses `<env root>/gnupg`, exported as `GNUPGHOME` to every child, git included (TS: `$HOME/.gnupg`, set only for its own gpg calls). gpg treats `$HOME/.gnupg` as its default home and then talks to the per-user agent socket (`/run/user/<uid>/gnupg/S.gpg-agent`), shared by all tests running in parallel (one test's `gpgconf --kill all` broke another's key generation and signing) and by the user's own agent. A non-default home gets a private agent socket directory, which `ShellGpg::stop` kills and removes. Each Rust test makes its own isolated environment, as in TS.
