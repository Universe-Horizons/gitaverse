/**
 * Domain model (module M-02): branded value types with smart constructors and the plain records
 * shared by every layer.
 *
 * Notes and deviations from the plan's interface sketch:
 *
 * 1. The sketch leaves several names undefined; this module defines them: `RepoId` (opaque id,
 *    `parseRepoId`), `StatusCode` (porcelain v2 letters `. M T A D R C U ? !`), `ConflictKind`
 *    (the seven unmerged XY pairs), `SubmoduleStatus`, `StatusModes`, `HunkHeader`,
 *    `TagAnnotation`, `AheadBehind`, `DiffStatus`, `ObjectFormat`.
 * 2. Additive helpers: `unsafeOid/RefName/RepoPath/RepoRelativePath/RepoId/Revspec` (throw via
 *    `invariant`, tests only), `parseRepoPath`, `nullOid`/`isNullOid`, `changeAreas`,
 *    `zeroGenerations`, `statusCodes`, `conflictKinds`.
 * 3. `parseOid` normalises upper case hex to lower case. `parseRefName(s, { allowPattern })`
 *    mirrors `git check-ref-format [--refspec-pattern]` (no `--allow-onelevel`) with one extra
 *    rule: a leading `-` is rejected (argv safety), which git itself would accept.
 * 4. `parseRepoRelativePath(s, { windows?, nfc? })`: a backslash is a separator only with
 *    `windows: true` (on POSIX it is a legal file name character). Empty or `.`-only paths are
 *    rejected; there is no relative path for the worktree root.
 * 5. `parseTrailers` treats a final paragraph as a trailer block only when every line is a
 *    trailer or a continuation (stricter than git's mixed-block heuristic).
 */
export {
  parseOid,
  unsafeOid,
  oidFormat,
  oidToBytes,
  oidFromBytes,
  nullOid,
  isNullOid,
} from './oid.js';
export type { Oid, ObjectFormat } from './oid.js';
export { parseRefName, unsafeRefName, refKind, shortRef } from './ref-name.js';
export type { RefName, RefKind, ParseRefNameOptions } from './ref-name.js';
export {
  parseRepoPath,
  unsafeRepoPath,
  parseRepoRelativePath,
  unsafeRepoRelativePath,
  joinRepoPath,
  parseRepoId,
  unsafeRepoId,
} from './paths.js';
export type { RepoPath, RepoRelativePath, RepoId, ParseRepoRelativePathOptions } from './paths.js';
export { parseRevspec, unsafeRevspec } from './revspec.js';
export type { Revspec } from './revspec.js';
export { formatIdentity, parseIdentity } from './identity.js';
export type { Identity } from './identity.js';
export { parseTrailers, formatTrailers } from './trailers.js';
export type { Trailer, ParsedTrailers } from './trailers.js';
export { statusCodes, conflictKinds, changeAreas, zeroGenerations } from './records.js';
export type {
  AheadBehind,
  Blob,
  BlobInfo,
  ChangeArea,
  Commit,
  CommitSummary,
  ConfigEntry,
  ConflictKind,
  Diff,
  DiffLine,
  DiffOptions,
  DiffStatus,
  FileDiff,
  FileDiffSummary,
  FileHistoryEntry,
  Generations,
  HeadState,
  Hunk,
  HunkHeader,
  Ref,
  RepositoryInfo,
  RepositoryOperationState,
  Signature,
  SignatureStatus,
  StashRef,
  StatusCode,
  StatusEntry,
  StatusModes,
  Submodule,
  SubmoduleStatus,
  TagAnnotation,
  TreeEntry,
  Worktree,
  WorkingTreeStatus,
} from './records.js';
