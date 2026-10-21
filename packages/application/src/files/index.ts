/**
 * Working files (module M-45): `WorkingFileService`, the backend of the built-in editor — read
 * and save worktree files with encoding and line-ending detection/choice, save-and-stage as one
 * undoable command, path-escape and symlink protection and external-change detection (features
 * F-144 backend, F-037).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-45), kept minimal:
 *
 * 1. `write` takes its options as a separate argument, as sketched (`{ encoding; eol; stage? }`),
 *    with additive members `bom` (default false), `expected` (stale-write detection, below) and
 *    `eol: 'keep'` (leave the content's endings untouched; `lf`/`crlf` rewrite them). It returns
 *    `CommandResult<WrittenFile>` instead of `CommandResult<void>`: the new `version` of the
 *    file is what the editor needs for its next `expected`, and `WrittenFile` carries the facts
 *    undo uses. Callers that ignore the value are unaffected.
 * 2. Stale-write detection is by `FileVersion` (`mtimeMs` + `size`), returned by `read`,
 *    `version` and `write`: a save with `expected` fails with `Stale` (`details.what` is
 *    `modified`, `deleted` or `created`) when the file differs; `expected: null` requires that
 *    the file does not exist. The check runs in the command's preconditions, inside the
 *    repository write lock. `changedSince` and `version` answer the editor's "changed on disk"
 *    question without reading the file. mtime has the file system's granularity; two writes of
 *    equal size inside one tick are not told apart.
 * 3. `file.write` is a new command kind but the pipeline's `commandKinds` list (M-18) is closed
 *    and owned by another module, so the kind is registered under its own name
 *    (`registerWorkingFileHandlers(registry, { fs })` / `workingFileHandlers`) and the service
 *    casts the spec type once. Nothing in the executor, journal or registry depends on the
 *    closed list. M-18's owner may append `'file.write'` to `commandKinds` (it then gets the
 *    `none` row of `undoGuarantees`; the real guarantee is `backupOnly`, because the handler
 *    backs up the dirty file like `discard` does) and the handler can drop its cast.
 * 4. The journal stores the command's parameters, which include the saved text: a save adds
 *    its content to the undo journal (needed for redo). Files above `maxFileBytes` (16 MiB by
 *    default) are refused.
 * 5. Undo restores files like the other worktree commands: a dirty file comes back from the
 *    backup commit (byte for byte), a file the save created is deleted, a clean tracked file
 *    is checked out from the restored index (so git's EOL and filter rules apply, as for
 *    `discard`). Compare-and-swap uses a 64-bit non-cryptographic fingerprint of the bytes
 *    (the application layer has no hashing port): it detects accidental edits, not forgery.
 * 6. The path rules are this module's own (`internal/paths.ts` of `local/` is not exported): relative or
 *    absolute input (also Windows) inside the worktree only, no `..`, no trailing separator, no
 *    `.git` segment in any spelling git recognises (`.GIT`, `git~1`, trailing dots), and on a
 *    Windows worktree no reserved device names, stream or wildcard characters. Symbolic links
 *    are followed for reading only when they resolve inside the worktree (`WorkingFile.symlink`
 *    is set); they are never written through.
 */
export { WorkingFileService, type WorkingFileServiceDeps } from './service.js';
export {
  registerWorkingFileHandlers,
  workingFileHandlers,
  type WorkingFileHandlerDeps,
} from './register.js';
export { fileWriteSchema, type FileWriteParams } from './handler.js';
export {
  defaultMaxFileBytes,
  fileWriteKind,
  writableEncodings,
  writeEols,
  type ExternalChange,
  type FileVersion,
  type ReadFileOptions,
  type WritableEncoding,
  type WorkingFile,
  type WriteEol,
  type WriteFileOptions,
  type WrittenFile,
} from './types.js';
export { resolveWorktreePath as resolveWorkingFilePath, type WorktreePath } from './paths.js';
export { fingerprint as fileFingerprint } from './fingerprint.js';
