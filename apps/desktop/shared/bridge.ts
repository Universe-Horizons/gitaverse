// The contract between the renderer and the Electron main process (exposed by the preload as
// `window.gitAverse`). Only plain, structured-clone-safe data crosses it.
import type {
  Author,
  BranchRef,
  Churn,
  Commit,
  FileChange,
  Hunk,
  Lane,
  Stash,
  WipFile,
} from '../src/model/types.js';

/** A failure, already rendered to a user-facing sentence. */
export interface BridgeError {
  readonly code: string;
  readonly message: string;
}

export type BridgeResult<T> =
  { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: BridgeError };

/** An operation in progress (rebase, merge, cherry-pick, revert), as git reports it. */
export interface RepoOperation {
  readonly kind: 'none' | 'merge' | 'rebase' | 'cherryPick' | 'revert' | 'bisect';
  readonly current?: number;
  readonly total?: number;
  readonly onto?: string;
}

/** A local branch, for the left panel. */
export interface LocalBranch {
  readonly name: string;
  readonly at: string;
  readonly current: boolean;
  readonly upstream: string | null;
  readonly ahead: number;
  readonly behind: number;
  /** Index into `lanes` when the branch has its own lane. */
  readonly lane: number | null;
}

export interface RemoteBranches {
  readonly remote: string;
  readonly branches: readonly BranchRef[];
}

/** One undo-journal entry, newest last. */
export interface JournalEntry {
  readonly id: string;
  readonly label: string;
  readonly undone: boolean;
}

/** Everything the window shows for one repository, built by the main process. */
export interface RepoSnapshot {
  readonly repoId: string;
  readonly path: string;
  readonly name: string;
  readonly commits: readonly Commit[];
  readonly lanes: readonly Lane[];
  /** Index into `lanes` of the checked-out branch (or the detached-HEAD lane). */
  readonly head: number;
  /** Branch name, or the short SHA when detached, or the unborn branch name. */
  readonly headName: string;
  readonly headState: 'branch' | 'detached' | 'unborn';
  readonly wip: readonly WipFile[];
  readonly stashes: readonly Stash[];
  /** Branches without a lane of their own (shown as pills on their tip). */
  readonly refs: readonly BranchRef[];
  readonly branches: readonly LocalBranch[];
  readonly tags: readonly BranchRef[];
  readonly remotes: readonly RemoteBranches[];
  readonly authors: Readonly<Record<string, Author>>;
  readonly operation: RepoOperation;
  readonly conflicted: readonly string[];
  readonly journal: readonly JournalEntry[];
  /** Commits loaded and whether the history has more. */
  readonly loaded: number;
  readonly complete: boolean;
}

/** Details fetched when a commit is selected. */
export interface CommitDetail {
  readonly oid: string;
  readonly body: string;
  readonly files: readonly FileChange[];
  readonly churn: Churn;
  readonly coAuthors: readonly string[];
  readonly authors: Readonly<Record<string, Author>>;
  readonly signed: boolean;
}

/** Turns a dropped `File` into its path on disk (Electron's `webUtils.getPathForFile`). */
export type PathForFile = (file: File) => string;

/** What a file diff compares. */
export type DiffTarget =
  | { readonly kind: 'unstaged' }
  | { readonly kind: 'staged' }
  | { readonly kind: 'commit'; readonly oid: string };

export interface FileDiff {
  readonly path: string;
  readonly hunks: readonly Hunk[];
  readonly binary: boolean;
  /** Set when the diff cannot be shown as text (untracked, binary, too large). */
  readonly note?: string;
}

/** A selection of lines within one hunk (indexes into the hunk's lines). */
export interface HunkSelection {
  readonly hunk: number;
  readonly lines?: readonly number[];
}

/** Every repository operation the window can ask for. */
export type RepoOp =
  | { readonly type: 'stage'; readonly paths: readonly string[] | 'all' }
  | { readonly type: 'unstage'; readonly paths: readonly string[] | 'all' }
  | { readonly type: 'discard'; readonly paths: readonly string[] }
  | { readonly type: 'stageHunks'; readonly path: string; readonly hunks: readonly HunkSelection[] }
  | {
      readonly type: 'unstageHunks';
      readonly path: string;
      readonly hunks: readonly HunkSelection[];
    }
  | {
      readonly type: 'discardHunks';
      readonly path: string;
      readonly hunks: readonly HunkSelection[];
    }
  | {
      readonly type: 'commit';
      readonly message: string;
      readonly amend: boolean;
      readonly noVerify: boolean;
    }
  | {
      readonly type: 'checkout';
      readonly target: string;
      readonly policy?: 'refuse' | 'autostash';
      readonly detach?: boolean;
    }
  | {
      readonly type: 'createBranch';
      readonly name: string;
      readonly at: string;
      readonly checkout: boolean;
    }
  | { readonly type: 'deleteBranch'; readonly name: string; readonly force: boolean }
  | { readonly type: 'createTag'; readonly name: string; readonly at: string }
  | { readonly type: 'stashPush'; readonly message?: string }
  | { readonly type: 'stashPop'; readonly index: number }
  | { readonly type: 'stashApply'; readonly index: number }
  | { readonly type: 'stashDrop'; readonly index: number }
  | { readonly type: 'fetch' }
  | { readonly type: 'pull'; readonly mode: 'auto' | 'ff-only' | 'rebase' }
  | {
      readonly type: 'push';
      readonly force: boolean;
      readonly setUpstream?: { readonly remote: string; readonly branch: string };
    }
  | { readonly type: 'cherryPick'; readonly oid: string }
  | { readonly type: 'revert'; readonly oid: string }
  | { readonly type: 'reset'; readonly oid: string; readonly mode: 'soft' | 'mixed' | 'hard' }
  | { readonly type: 'merge'; readonly source: string }
  | { readonly type: 'rebase'; readonly onto: string }
  | { readonly type: 'continue' }
  | { readonly type: 'abort' }
  | { readonly type: 'skip' }
  | { readonly type: 'undo' }
  | { readonly type: 'redo' };

export interface OpOutcome {
  /** Short description of what happened (for the toast). */
  readonly message: string;
  readonly warnings: readonly string[];
  /** True when the operation stopped on conflicts. */
  readonly conflicts: boolean;
  /** The repository after the operation. */
  readonly snapshot: RepoSnapshot;
}

export interface RecentRepository {
  readonly path: string;
  readonly name: string;
  readonly lastOpenedAt: number;
  readonly missing: boolean;
  readonly favourite: boolean;
}

/** A username/password, passphrase or host-key prompt raised by git. */
export interface CredentialPrompt {
  readonly requestId: string;
  readonly kind: 'username' | 'password' | 'passphrase' | 'hostKey' | 'other';
  readonly prompt: string;
  readonly host?: string;
  readonly username?: string;
}

export type CredentialAnswer =
  | {
      readonly username?: string;
      readonly password?: string;
      readonly remember?: 'session' | 'never';
    }
  | { readonly accept: boolean }
  | null;

/** `window.gitAverse`, present only inside the Electron app. */
export interface GitBridge {
  /** Repositories passed on the command line (`git-averse <path>`). */
  launchPaths(): Promise<readonly string[]>;
  pickFolder(): Promise<string | null>;
  recents(): Promise<BridgeResult<readonly RecentRepository[]>>;
  open(path: string): Promise<BridgeResult<RepoSnapshot>>;
  close(repoId: string): Promise<void>;
  refresh(repoId: string, limit?: number): Promise<BridgeResult<RepoSnapshot>>;
  details(repoId: string, oid: string): Promise<BridgeResult<CommitDetail>>;
  churn(
    repoId: string,
    oids: readonly string[],
  ): Promise<BridgeResult<Readonly<Record<string, Churn>>>>;
  diff(repoId: string, target: DiffTarget, path: string): Promise<BridgeResult<FileDiff>>;
  run(repoId: string, op: RepoOp): Promise<BridgeResult<OpOutcome>>;
  respondCredential(requestId: string, answer: CredentialAnswer): Promise<void>;
  openTerminal(path: string): Promise<BridgeResult<null>>;
  /** The repository changed on disk (watcher) or through another window. */
  onChanged(fn: (repoId: string) => void): () => void;
  onCredential(fn: (prompt: CredentialPrompt) => void): () => void;
  /** Progress of the running network operation (0–100, or -1 when unknown). */
  onProgress(fn: (repoId: string, label: string, pct: number) => void): () => void;
  /** Path of a file or folder dropped on the window ('' when it has none). */
  pathForFile: PathForFile;
}

/** IPC channel names (main ↔ preload). */
export const channels = {
  invoke: 'git-averse:invoke',
  changed: 'git-averse:changed',
  credential: 'git-averse:credential',
  progress: 'git-averse:progress',
} as const;

/** Methods forwarded through `channels.invoke` as `[method, ...args]`. */
export const invokeMethods = [
  'launchPaths',
  'pickFolder',
  'recents',
  'open',
  'close',
  'refresh',
  'details',
  'churn',
  'diff',
  'run',
  'respondCredential',
  'openTerminal',
] as const;
export type InvokeMethod = (typeof invokeMethods)[number];
