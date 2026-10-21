/**
 * Signing service (module M-21): signing status, GPG/SSH key listing, signing presets
 * (`gpg.format`, `user.signingkey`, `gpg.program`, `commit.gpgsign`, `tag.gpgsign`) at local or
 * global scope, allowed signers management and verification badges (F-049, F-050, F-054).
 *
 * Deviations from the plan's interface sketch, kept minimal:
 *
 * 1. `SigningService` deps gain an optional `executor`. `configure` must return a
 *    `CommandResult<void>`, which only the command pipeline can produce (lock, journal, undo).
 *    With an executor, `configure` runs the `signing.configure` command; without one it applies
 *    the preset directly and fabricates a result (`opId` `signing-<n>`, no journal entry).
 * 2. Sessions are typed as `SigningSession = Pick<RepositorySession, 'info' | 'engine'>`;
 *    every `RepositorySession` is one.
 * 3. `SigningConfig` gains an optional `allowedSignersFile`; for SSH, `configure` fills in a
 *    default (`<home>/.config/git/allowed_signers` globally, `<commonDir>/allowed_signers`
 *    locally) when git has none, and creates the empty file. `allowedSigners.add/remove` require
 *    the file to be configured (`PreconditionFailed` otherwise).
 * 4. `signing.configure` is the only command kind (`commandKinds` has no other signing kind);
 *    its params are not narrowed by declaration merging: it is the last kind left at
 *    `unknown`, and narrowing it collapses `CommandParams[CommandKind]` into a closed union
 *    that the generic executor and journal (M-18) no longer compile against. The handler
 *    re-types the params the executor validated; `SigningConfig` documents the shape. The
 *    result records the previous and written values; undo restores them and answers
 *    `UndoConflict` when the keys changed since.
 * 5. The `GpgPort` contract suite lives with its adapter (`adapter-gpg`, M-22), which binds it
 *    to both the real gpg and the scripted spawner; application tests may not import adapters.
 */
export {
  SigningService,
  type AllowedSignersApi,
  type SigningServiceDeps,
  type SigningSession,
} from './service.js';
export { signingHandlers } from './configure.js';
export type {
  AllowedSigner,
  SigningConfig,
  SigningConfigureOutcome,
  SigningFormat,
  SigningProblem,
  SigningScope,
  SigningStatus,
  SshPublicKey,
} from './types.js';
