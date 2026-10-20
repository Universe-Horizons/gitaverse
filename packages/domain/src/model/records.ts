import type { Identity } from './identity.js';
import type { Oid, ObjectFormat } from './oid.js';
import type { RepoId, RepoPath, RepoRelativePath } from './paths.js';
import type { RefName } from './ref-name.js';
import type { Trailer } from './trailers.js';

/** An identity with a point in time: Unix seconds and the author's UTC offset in minutes. */
export interface Signature extends Identity {
  readonly time: number;
  readonly offsetMinutes: number;
}

/** Verification state of a commit or tag signature. */
export interface SignatureStatus {
  readonly state:
    'good' | 'bad' | 'untrusted' | 'expired' | 'expiredKey' | 'revoked' | 'missingKey' | 'none';
  readonly signer?: string;
  readonly key?: string;
}

/** Static facts about an opened repository. */
export interface RepositoryInfo {
  readonly id: RepoId;
  /** Worktree root, `null` for a bare repository. */
  readonly worktree: RepoPath | null;
  readonly gitDir: RepoPath;
  readonly commonDir: RepoPath;
  readonly isBare: boolean;
  readonly isShallow: boolean;
  readonly objectFormat: ObjectFormat;
}

/** A fully loaded commit. */
export interface Commit {
  readonly oid: Oid;
  readonly tree: Oid;
  readonly parents: readonly Oid[];
  readonly author: Signature;
  readonly committer: Signature;
  readonly subject: string;
  readonly body: string;
  readonly signature?: SignatureStatus;
  readonly trailers?: readonly Trailer[];
}

/** The lightweight commit projection used by lists such as file history. */
export interface CommitSummary {
  readonly oid: Oid;
  readonly parents: readonly Oid[];
  readonly author: Signature;
  readonly subject: string;
}

/** Message and tagger of an annotated tag. */
export interface TagAnnotation {
  readonly tagger?: Signature;
  readonly subject: string;
  readonly body: string;
  readonly signature?: SignatureStatus;
}

/** Commits ahead of and behind a comparison base. */
export interface AheadBehind {
  readonly ahead: number;
  readonly behind: number;
}

/** A branch, remote branch or tag. */
export interface Ref {
  readonly name: RefName;
  readonly oid: Oid;
  readonly objectType: 'commit' | 'tag' | 'tree' | 'blob';
  /** For annotated tags: the object the tag finally points at. */
  readonly peeled?: Oid;
  readonly isHead: boolean;
  readonly upstream?: RefName;
  readonly upstreamRemote?: string;
  readonly track?: AheadBehind & { readonly gone?: boolean };
  /** Worktree that has this branch checked out. */
  readonly worktreePath?: string;
  readonly annotation?: TagAnnotation;
  readonly aheadBehindHead?: AheadBehind;
}

/** Where HEAD points. */
export interface HeadState {
  readonly kind: 'branch' | 'detached' | 'unborn';
  readonly ref?: RefName;
  readonly oid?: Oid;
}

/**
 * One side of a porcelain-v2 `XY` status pair: `.` unmodified, `M` modified, `T` type change,
 * `A` added, `D` deleted, `R` renamed, `C` copied, `U` unmerged, `?` untracked, `!` ignored.
 */
export const statusCodes = ['.', 'M', 'T', 'A', 'D', 'R', 'C', 'U', '?', '!'] as const;
export type StatusCode = (typeof statusCodes)[number];

/** The seven unmerged `XY` combinations of `git status` (DD, AU, UD, UA, DU, AA, UU). */
export const conflictKinds = [
  'bothDeleted',
  'addedByUs',
  'deletedByThem',
  'addedByThem',
  'deletedByUs',
  'bothAdded',
  'bothModified',
] as const;
export type ConflictKind = (typeof conflictKinds)[number];

/** Submodule flags of a status entry (`S<c><m><u>` in porcelain v2). */
export interface SubmoduleStatus {
  readonly commitChanged: boolean;
  readonly trackedChanges: boolean;
  readonly untrackedChanges: boolean;
}

/** Octal file modes (`'000000'` when absent) at HEAD, in the index and in the worktree. */
export interface StatusModes {
  readonly head: string;
  readonly index: string;
  readonly worktree: string;
}

/** One changed path of the working tree. */
export interface StatusEntry {
  readonly path: RepoRelativePath;
  readonly origPath?: RepoRelativePath;
  readonly index: StatusCode;
  readonly worktree: StatusCode;
  readonly submodule?: SubmoduleStatus;
  readonly modes: StatusModes;
  readonly conflict?: ConflictKind;
  /** The path was not valid UTF-8 and was decoded lossily. */
  readonly pathLossy: boolean;
}

/** An unfinished multi-step operation, derived from `.git` state files. */
export type RepositoryOperationState =
  | { readonly kind: 'none' }
  | { readonly kind: 'merge'; readonly heads: readonly Oid[] }
  | {
      readonly kind: 'rebase';
      readonly interactive: boolean;
      readonly onto?: Oid;
      readonly headName?: RefName;
      readonly current?: number;
      readonly total?: number;
    }
  | { readonly kind: 'cherryPick'; readonly head: Oid }
  | { readonly kind: 'revert'; readonly head: Oid }
  | { readonly kind: 'bisect' };

/** HEAD, upstream, changed paths and in-progress operation of a worktree. */
export interface WorkingTreeStatus {
  readonly head: HeadState;
  readonly upstream?: { readonly ref: RefName; readonly ahead: number; readonly behind: number };
  readonly entries: readonly StatusEntry[];
  readonly stashCount?: number;
  readonly operation: RepositoryOperationState;
  readonly untrackedMode: 'all' | 'normal' | 'no';
  /** The entry list was cut at a configured limit. */
  readonly truncated: boolean;
}

/** Change letter of a diff file (`git diff --name-status`). */
export type DiffStatus = 'A' | 'M' | 'D' | 'R' | 'C' | 'T' | 'U' | 'X';

/** One file in a diff listing, without hunks. */
export interface FileDiffSummary {
  readonly path: RepoRelativePath;
  readonly origPath?: RepoRelativePath;
  readonly status: DiffStatus;
  /** Rename/copy similarity, 0-100. */
  readonly similarity?: number;
  readonly additions?: number;
  readonly deletions?: number;
  readonly binary: boolean;
  readonly modeOld?: string;
  readonly modeNew?: string;
  readonly submodule?: boolean;
}

/** The files of a diff. */
export interface Diff {
  readonly files: readonly FileDiffSummary[];
  readonly truncated: boolean;
}

/** `@@ -oldStart,oldLines +newStart,newLines @@ section` */
export interface HunkHeader {
  readonly oldStart: number;
  readonly oldLines: number;
  readonly newStart: number;
  readonly newLines: number;
  /** Text after the closing `@@` (usually the enclosing function). */
  readonly section?: string;
}

/** One line of a hunk; `text` excludes the `+`/`-`/space marker and the line terminator. */
export interface DiffLine {
  readonly kind: 'context' | 'add' | 'del';
  readonly text: string;
  readonly oldNo?: number;
  readonly newNo?: number;
  /** Followed by `\ No newline at end of file`. */
  readonly noNewline?: boolean;
}

export interface Hunk {
  readonly header: HunkHeader;
  readonly lines: readonly DiffLine[];
}

/** A file diff with its hunks. */
export interface FileDiff extends FileDiffSummary {
  readonly hunks: readonly Hunk[];
  readonly eol: 'lf' | 'crlf' | 'mixed';
  readonly truncated: boolean;
  readonly noNewlineAtEof: { readonly old: boolean; readonly new: boolean };
}

/** Options that change what `git diff` reports. */
export interface DiffOptions {
  readonly ignoreWhitespace?: 'none' | 'eol' | 'change' | 'all';
  readonly context?: number;
  readonly renames?: boolean;
  readonly copies?: boolean;
  readonly renameLimit?: number;
  readonly algorithm?: 'myers' | 'minimal' | 'patience' | 'histogram';
  /** Truncate a file diff beyond this many bytes. */
  readonly maxBytes?: number;
}

/** A stash entry (`stash@{index}`) with the commits git builds for it. */
export interface StashRef {
  readonly index: number;
  readonly oid: Oid;
  readonly baseOid: Oid;
  readonly indexOid: Oid;
  readonly untrackedOid?: Oid;
  readonly message: string;
  /** Unix seconds. */
  readonly time: number;
}

/** An entry of `git worktree list`. */
export interface Worktree {
  readonly path: RepoPath;
  readonly head?: Oid;
  readonly branch?: RefName;
  readonly isBare: boolean;
  readonly isDetached: boolean;
  readonly locked?: { readonly reason?: string };
  readonly prunable?: { readonly reason?: string };
  readonly isMain: boolean;
}

export interface Submodule {
  readonly name: string;
  readonly path: RepoRelativePath;
  readonly url?: string;
  readonly head?: Oid;
  readonly state: 'initialized' | 'uninitialized' | 'modified' | 'conflict' | 'missing';
}

/** One `git config --list --show-origin --show-scope` entry. */
export interface ConfigEntry {
  readonly key: string;
  readonly value: string;
  readonly scope: 'system' | 'global' | 'local' | 'worktree' | 'command';
  /** Where it was read from, e.g. `file:/home/u/.gitconfig`. */
  readonly origin: string;
}

/** Cheap facts about a blob. */
export interface BlobInfo {
  readonly isBinary: boolean;
  readonly mime?: string;
  readonly size: number;
}

/** Blob content, possibly cut at a size limit (`truncated`; `size` is the full size). */
export interface Blob {
  readonly oid: Oid;
  readonly size: number;
  readonly bytes: Uint8Array;
  readonly truncated: boolean;
  readonly info: BlobInfo;
}

/** A tree entry as in `git ls-tree`. */
export interface TreeEntry {
  readonly path: RepoRelativePath;
  /** Octal mode string, e.g. `100644`, `100755`, `120000`, `040000`, `160000`. */
  readonly mode: string;
  readonly type: 'blob' | 'tree' | 'commit';
  readonly oid: Oid;
  readonly size?: number;
}

/** A commit that touched a file, with the file's name at that commit. */
export interface FileHistoryEntry {
  readonly commit: CommitSummary;
  readonly path: RepoRelativePath;
  readonly previousPath?: RepoRelativePath;
  readonly status: 'A' | 'M' | 'D' | 'R' | 'C' | 'T';
}

/** What a monotonically increasing change counter tracks. */
export const changeAreas = [
  'refs',
  'head',
  'index',
  'worktree',
  'stash',
  'config',
  'opState',
  'objects',
] as const;
export type ChangeArea = (typeof changeAreas)[number];

/** One counter per {@link ChangeArea}; compared to detect stale caches. */
export type Generations = Readonly<Record<ChangeArea, number>>;

/** All counters at zero. */
export function zeroGenerations(): Generations {
  return {
    refs: 0,
    head: 0,
    index: 0,
    worktree: 0,
    stash: 0,
    config: 0,
    opState: 0,
    objects: 0,
  };
}
