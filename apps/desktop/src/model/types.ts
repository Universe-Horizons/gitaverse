// View-model types for the renderer. They mirror what the headless core will feed the UI.

export type FileStatus = 'A' | 'M' | 'D' | 'R' | 'C';
export type StageState = 'u' | 's' | 'partial';
export type LineKind = ' ' | '+' | '-';

export interface FileChange {
  readonly p: string;
  readonly s: FileStatus;
}

export interface WipFile extends FileChange {
  readonly st: StageState;
}

export interface Author {
  readonly name: string;
  readonly color: string;
  /** Two letters for avatars (default: the author key). */
  readonly initials?: string;
}

export interface Commit {
  readonly id: string;
  readonly lane: number;
  readonly parents: readonly string[];
  readonly msg: string;
  readonly author: string;
  readonly col: number;
  readonly ts: number;
  readonly tags: readonly string[];
  readonly body: string;
  readonly co: readonly string[];
  readonly files?: readonly FileChange[];
  /** Lines and files changed, when known (real repositories load it in the background). */
  readonly churn?: Churn;
  /** Real repositories: true when the signature verified as good. */
  readonly signed?: boolean;
}

export interface Lane {
  readonly name: string;
  readonly color: string;
  readonly up: string | null;
  readonly remote: string | null;
  readonly upstream?: string;
  readonly ahead: number;
  readonly behind: number;
  readonly pr?: number;
  readonly conflict?: string | null;
  /** Full ref name (`refs/heads/…`, `refs/remotes/…`) for real repositories. */
  readonly ref?: string;
  /** Real repositories: a local branch, a remote-only branch, detached HEAD, or merged history. */
  readonly kind?: 'local' | 'remote' | 'detached' | 'merged';
}

export interface Stash {
  readonly base: string;
  readonly msg: string;
  readonly files: readonly WipFile[];
}

export interface BranchRef {
  readonly name: string;
  readonly at: string;
}

/** One diff line: kind, old line number, new line number, text. */
export type DiffLine = readonly [LineKind, number | null, number | null, string];

export interface Hunk {
  readonly h: string;
  readonly lines: readonly DiffLine[];
}

export interface Churn {
  readonly add: number;
  readonly del: number;
  readonly files: number;
}

export interface MergeContext {
  readonly ctx: readonly string[];
}

export interface MergeConflict {
  readonly id: 'h1' | 'h2';
  readonly base: readonly string[];
  readonly cur: readonly string[];
  readonly inc: readonly string[];
}

export type MergeBlock = MergeContext | MergeConflict;

export interface PullRequest {
  readonly n: number;
  readonly title: string;
  readonly lane: number;
  readonly target: string;
  readonly author: string;
  readonly state: string;
  readonly reviewers: readonly { readonly a: string; readonly s: string; readonly c: string }[];
  readonly checks: readonly { readonly n: string; readonly ok: boolean; readonly d: string }[];
  readonly comments: readonly { readonly a: string; readonly t: string; readonly b: string }[];
  readonly files: number;
  readonly adds: number;
  readonly dels: number;
}

/** A styled run of text in a diff or code line. */
export interface Segment {
  readonly t: string;
  readonly c: string;
  readonly bg: string;
}
