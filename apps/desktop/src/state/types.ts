import type {
  CredentialPrompt,
  FileDiff,
  JournalEntry,
  LocalBranch,
  RecentRepository,
  RemoteBranches,
  RepoOperation,
} from '../../shared/bridge';
import type { SizeBy } from '../model/graph';
import type { MergeChoices } from '../model/merge';
import type { TodoItem } from '../model/rebase';
import type { BranchRef, Commit, FileStatus, Lane, Stash, WipFile } from '../model/types';

export type Theme = 'dark' | 'light' | 'hc';
export type TabKind = 'repo' | 'loading' | 'start';
export type Modal =
  | 'ir'
  | 'force'
  | 'pushUp'
  | 'reset'
  | 'checkout'
  | 'branch'
  | 'keys'
  | 'clone'
  | 'pr'
  | 'credential';
export type PullMode = 'ff' | 'ffonly' | 'rebase';
export type ResetMode = 'soft' | 'mixed' | 'hard';
export type DiffMode = 'unified' | 'split';

/** 'WIP' selects the working-changes node; anything else is a commit id. */
export type Selection = string;
export const WIP = 'WIP';

export interface Tab {
  /** Stable identity (per-tab repository state is kept under it). */
  readonly id: string;
  readonly name: string;
  readonly kind: TabKind;
  /** A real repository: its path and the core's session id. Absent for the demo. */
  readonly path?: string;
  readonly repoId?: string;
}

/** Facts about a real repository that the view model does not carry. */
export interface RepoMeta {
  readonly path: string;
  readonly name: string;
  readonly headName: string;
  readonly headState: 'branch' | 'detached' | 'unborn';
  readonly branches: readonly LocalBranch[];
  readonly tags: readonly BranchRef[];
  readonly remotes: readonly RemoteBranches[];
  readonly operation: RepoOperation;
  readonly conflicted: readonly string[];
  readonly journal: readonly JournalEntry[];
  readonly complete: boolean;
}

/** The diff shown for the selected file of a real repository. */
export interface DiffState {
  readonly key: string;
  readonly loading: boolean;
  readonly data?: FileDiff;
  readonly error?: string;
}

export interface SelectedFile {
  readonly p: string;
  readonly s: FileStatus;
  readonly src: 'wip' | 'commit';
  /** For working-copy files: which side to show (default unstaged). */
  readonly area?: 'unstaged' | 'staged';
}

export interface ToastAction {
  readonly label: string;
  readonly run: () => void;
}

export interface Toast {
  readonly id: string;
  readonly msg: string;
  readonly icon?: string;
  readonly kind?: 'error';
  readonly undo?: boolean;
  readonly fix?: string;
  readonly actions?: readonly ToastAction[];
}

export interface ToastOptions {
  readonly icon?: string;
  readonly kind?: 'error';
  readonly undo?: boolean;
  readonly fix?: string;
  readonly actions?: readonly ToastAction[];
  readonly ms?: number;
}

export interface Confirm {
  readonly title: string;
  readonly body: string;
  readonly label: string;
  readonly danger?: boolean;
  readonly run: () => void;
}

export interface ContextMenu {
  readonly x: number;
  readonly y: number;
  /** Commit id, for the commit menu. */
  readonly id?: string;
  /** Lane index, for the branch menu. */
  readonly lane?: number;
}

export interface DropMenu {
  readonly src: number;
  readonly dst: number;
  readonly x: number;
  readonly y: number;
}

export interface Operation {
  readonly label: string;
  /** 0–100, or -1 while the progress is unknown. */
  readonly pct: number;
}

export interface CloneForm {
  readonly url: string;
  readonly dest: string;
  readonly depth: boolean;
  readonly single: boolean;
  readonly blobless: boolean;
  readonly sparse: boolean;
  /** Progress while cloning, null when idle. */
  readonly pct: number | null;
}

export interface PrForm {
  readonly src: number;
  readonly dst: number;
  readonly title: string;
  readonly draft: boolean;
}

/** The part of the state that undo/redo restores. */
export interface Snapshot {
  readonly commits: readonly Commit[];
  readonly lanes: readonly Lane[];
  readonly wip: readonly WipFile[];
  readonly stashes: readonly Stash[];
  readonly refs: readonly BranchRef[];
  readonly rebase: RebaseState | null;
  readonly head: number;
  readonly hunkStaged: Readonly<Record<string, Readonly<Record<number, boolean>>>>;
  readonly mc: MergeChoices;
  readonly bottom: 'diff' | 'merge';
  readonly sel: Selection;
}

export interface RebaseState {
  readonly snap: Snapshot;
  readonly pending: Commit;
  readonly resolved: boolean;
}

export interface HistoryEntry {
  readonly label: string;
  /** The state to restore (demo only; real repositories undo through the core's journal). */
  readonly snap?: Snapshot;
}

export interface AppState extends Snapshot {
  readonly tabs: readonly Tab[];
  readonly active: number;
  readonly theme: Theme;
  readonly hoverLane: number | null;
  readonly hoverNode: string | null;
  readonly hidden: Readonly<Record<number, boolean>>;
  readonly solo: number | null;
  readonly smart: boolean;
  readonly selFile: SelectedFile | null;
  readonly diffMode: DiffMode;
  readonly ws: boolean;
  readonly selLines: Readonly<Record<string, true>>;
  readonly summary: string;
  readonly desc: string;
  readonly amend: boolean;
  readonly skipHooks: boolean;
  readonly hook: { readonly running?: boolean; readonly failed?: boolean } | null;
  readonly hookFailedOnce: boolean;
  readonly showBase: boolean;
  readonly rp: 'auto' | 'pr';
  readonly modal: Modal | null;
  readonly confirm: Confirm | null;
  readonly palette: boolean;
  readonly pq: string;
  readonly pIdx: number;
  readonly ctx: ContextMenu | null;
  readonly toasts: readonly Toast[];
  readonly hist: readonly HistoryEntry[];
  readonly fut: readonly HistoryEntry[];
  readonly op: Operation | null;
  readonly lastFetch: string;
  readonly search: string;
  readonly ir: readonly TodoItem[];
  readonly irFocus: number;
  readonly irLane: number;
  readonly irOnto: number;
  readonly drop: DropMenu | null;
  readonly dragOver: number | null;
  readonly pullMenu: boolean;
  readonly pullMode: PullMode;
  readonly leftOpen: boolean;
  readonly rightOpen: boolean;
  readonly collapsed: Readonly<Record<string, boolean>>;
  readonly filter: string;
  readonly listTree: boolean;
  readonly clone: CloneForm;
  readonly resetMode: ResetMode;
  readonly resetTarget: string | null;
  readonly prForm: PrForm;
  readonly newBranch: string;
  readonly branchAt: string | null;
  readonly coTarget: number | null;
  readonly loaded: number;
  readonly startQ: string;
  readonly zoom: number;
  readonly sizeBy: SizeBy;
  /** Real repositories only. */
  readonly repo: RepoMeta | null;
  readonly diff: DiffState | null;
  readonly credential: CredentialPrompt | null;
  /** Recent repositories (Electron), null until loaded. */
  readonly recents: readonly RecentRepository[] | null;
  readonly pushRemote: string;
}
