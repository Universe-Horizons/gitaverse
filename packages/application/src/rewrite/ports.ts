/**
 * The rewrite ports the services use (architecture.md §5; implemented by M-29's git CLI rewrite
 * engine), declared structurally here, and how a session's ports are found.
 *
 * `@git-averse/ports` does not define these ports yet and `application` may not import
 * `@git-averse/git-cli-engine` (where M-29 declares them), so the shapes below mirror M-29's
 * `types.ts` member for member (only the members the services call). An M-29 `RewriteEngine`
 * therefore satisfies {@link RewritePorts} as is. When the lead moves the ports into
 * `ports/src/git/` and adds them to `GitEngine`, these declarations become re-exports and the
 * default source ({@link enginePortsSource}) finds them on `session.engine` without any change.
 */
import type {
  ConflictKind,
  Oid,
  RefName,
  RepoRelativePath,
  RepositoryInfo,
  RepositoryOperationState,
  Revspec,
} from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import type { RepositorySession } from '../session/index.js';

/** One index stage of a conflicted path. */
export interface StageInfo {
  /** Octal mode: `100644`, `100755`, `120000` (symlink) or `160000` (submodule). */
  readonly mode: string;
  readonly oid: Oid;
}

/** What kind of object a conflicted path holds. */
export type ConflictEntryType = 'file' | 'symlink' | 'submodule';

/** A conflicted path and its stages: 1 = base, 2 = ours, 3 = theirs. */
export interface ConflictEntry {
  readonly path: RepoRelativePath;
  readonly pathLossy: boolean;
  readonly kind: ConflictKind;
  readonly type: ConflictEntryType;
  readonly base?: StageInfo;
  readonly ours?: StageInfo;
  readonly theirs?: StageInfo;
}

/** The content of one stage. */
export interface StageContent extends StageInfo {
  readonly size: number;
  readonly bytes: Uint8Array;
  readonly truncated: boolean;
}

/** The stages of one conflicted path with their contents. */
export interface ConflictStages {
  readonly path: RepoRelativePath;
  readonly kind: ConflictKind;
  readonly type: ConflictEntryType;
  readonly base?: StageContent;
  readonly ours?: StageContent;
  readonly theirs?: StageContent;
}

/** Which side a quick resolve takes. */
export type ConflictTakeSide = 'ours' | 'theirs';

/** Conflicted paths of the index (M-29 `ConflictPort`). */
export interface ConflictPort {
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly ConflictEntry[]>;
  stages(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    o?: CallOptions & { readonly maxBytes?: number },
  ): AsyncResult<ConflictStages>;
  takeSide(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    side: ConflictTakeSide,
    o?: CallOptions,
  ): AsyncResult<void>;
  markResolved(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    o?: CallOptions,
  ): AsyncResult<void>;
}

/** Why a command stopped before finishing. */
export type StopReason = 'conflicts' | 'edit' | 'break' | 'exec' | 'empty' | 'hook' | 'other';

/** A command stopped part-way (continue, skip or abort it through the sequencer). */
export interface StoppedOutcome {
  readonly status: 'stopped';
  readonly reason: StopReason;
  readonly operation: RepositoryOperationState;
  readonly conflicts: readonly ConflictEntry[];
  readonly head: Oid | null;
}

/** Result of {@link MergePort.merge}. */
export type MergeOutcome =
  | { readonly status: 'fastForward' | 'merged' | 'upToDate'; readonly head: Oid | null }
  | { readonly status: 'squashed'; readonly head: Oid | null }
  | StoppedOutcome;

/** Result of a rebase, a cherry-pick and of continuing or skipping. */
export type SequenceOutcome =
  | {
      readonly status: 'completed';
      readonly head: Oid | null;
      readonly autostash?: 'applied' | 'conflicted';
    }
  | { readonly status: 'upToDate'; readonly head: Oid | null }
  | StoppedOutcome;

/** Options of {@link MergePort.merge}. */
export interface MergeOptions {
  readonly source: Revspec;
  readonly ff: 'auto' | 'only' | 'no';
  readonly squash?: boolean;
  readonly message?: string;
  readonly allowUnrelatedHistories?: boolean;
  readonly noVerify?: boolean;
}

/** One informational message of `git merge-tree`. */
export interface MergeMessage {
  readonly paths: readonly RepoRelativePath[];
  readonly type: string;
  readonly message: string;
}

/** The merge computed without touching index or worktree. */
export interface MergePreview {
  readonly tree: Oid;
  readonly clean: boolean;
  readonly conflicts: readonly ConflictEntry[];
  readonly messages: readonly MergeMessage[];
}

/** Merging (M-29 `MergePort`). */
export interface MergePort {
  merge(repo: RepositoryInfo, opts: MergeOptions, o?: CallOptions): AsyncResult<MergeOutcome>;
  preview(
    repo: RepositoryInfo,
    base: Revspec | null,
    ours: Revspec,
    theirs: Revspec,
    o?: CallOptions,
  ): AsyncResult<MergePreview>;
}

/** Actions of a todo item that replays a commit. */
export type RebaseCommitAction = 'pick' | 'reword' | 'edit' | 'squash' | 'fixup' | 'drop';

/** One item of an interactive rebase todo (M-29 `RebaseTodoItem`). */
export type RebaseTodoItem =
  | {
      readonly action: RebaseCommitAction;
      readonly oid: Oid;
      readonly subject?: string;
      readonly message?: string;
      readonly fixupMessage?: 'discard' | 'use';
    }
  | { readonly action: 'exec'; readonly command: string }
  | { readonly action: 'break' }
  | { readonly action: 'label' | 'reset'; readonly label: string }
  | {
      readonly action: 'merge';
      readonly heads: readonly string[];
      readonly original?: Oid;
      readonly message?: string;
    }
  | { readonly action: 'update-ref'; readonly ref: RefName };

/** Options of {@link RebasePort.start}. */
export interface RebaseStartOptions {
  readonly upstream?: Revspec;
  readonly onto?: Revspec;
  readonly range?: { readonly from: Revspec; readonly to?: RefName };
  readonly interactive?: readonly RebaseTodoItem[];
  readonly rebaseMerges?: boolean | 'rebase-cousins';
  readonly root?: boolean;
  readonly autostash?: boolean;
  readonly updateRefs?: boolean;
}

/** Rebasing (M-29 `RebasePort`). */
export interface RebasePort {
  start(
    repo: RepositoryInfo,
    opts: RebaseStartOptions,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome>;
}

/** Options of {@link CherryPickPort.pick}. */
export interface CherryPickOptions {
  readonly oids: readonly Oid[];
  readonly mainline?: number;
  readonly noCommit?: boolean;
  readonly recordOrigin?: boolean;
  readonly allowEmpty?: boolean;
  readonly keepRedundant?: boolean;
}

/** Cherry-picking (M-29 `CherryPickPort`). */
export interface CherryPickPort {
  pick(
    repo: RepositoryInfo,
    opts: CherryPickOptions,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome>;
}

/** What is in progress and where it stopped. */
export interface SequencerState {
  readonly operation: RepositoryOperationState;
  readonly conflicts: readonly ConflictEntry[];
  readonly stoppedAt?: Oid;
  readonly remaining?: number;
}

/** Continuing, skipping and aborting the operation in progress (M-29 `SequencerPort`). */
export interface SequencerPort {
  state(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequencerState>;
  continue(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequenceOutcome>;
  skip(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequenceOutcome>;
  abort(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void>;
}

/** An external merge tool as a program and argument template (never a shell string). */
export interface MergeToolCommand {
  readonly executable: string;
  readonly args: readonly string[];
  readonly trustExitCode?: boolean;
}

/** Result of {@link MergeToolPort.launch}. */
export interface MergeToolResult {
  readonly exitCode: number | null;
  readonly resolved: boolean;
}

/** Launching an external merge tool on one conflicted file (M-29 `MergeToolPort`). */
export interface MergeToolPort {
  launch(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    tool: MergeToolCommand,
    o?: CallOptions,
  ): AsyncResult<MergeToolResult>;
}

/** The rewrite ports of one engine (an M-29 `RewriteEngine` is one). */
export interface RewritePorts {
  readonly merge: MergePort;
  readonly rebase: RebasePort;
  readonly cherryPick: CherryPickPort;
  readonly sequencer: SequencerPort;
  readonly conflicts: ConflictPort;
  /** Optional: external merge tools (`Unsupported` without it). */
  readonly mergeTool?: MergeToolPort;
}

/**
 * Where the rewrite ports of a session come from: one engine for every session (the ports take
 * the repository as an argument), or a function of the session. Absent: the session's engine
 * itself ({@link enginePortsSource}).
 */
export type RewritePortsSource =
  RewritePorts | ((session: RepositorySession) => RewritePorts | undefined);

const requiredKeys = ['merge', 'rebase', 'cherryPick', 'sequencer', 'conflicts'] as const;

function isPortRecord(x: unknown): x is RewritePorts {
  if (typeof x !== 'object' || x === null) return false;
  return requiredKeys.every((k) => {
    const v: unknown = Reflect.get(x, k);
    return typeof v === 'object' && v !== null;
  });
}

/**
 * The rewrite ports carried by the session's engine (`engine.merge`, `engine.rebase`, ...), the
 * 0.4 members `GitEngine` announces; `undefined` while the engine has none.
 */
export function enginePortsSource(session: RepositorySession): RewritePorts | undefined {
  const engine: unknown = session.engine;
  return isPortRecord(engine) ? engine : undefined;
}

/** Resolves the ports of `session` from `source` (default: the session's engine). */
export function rewritePortsOf(
  session: RepositorySession,
  source: RewritePortsSource | undefined,
): Result<RewritePorts> {
  const ports =
    source === undefined
      ? enginePortsSource(session)
      : typeof source === 'function'
        ? source(session)
        : source;
  if (ports === undefined || !isPortRecord(ports)) {
    return err(
      AppError.create({
        code: 'Unsupported',
        message: {
          key: 'rewrite.portsUnsupported',
          fallback: 'The repository engine cannot merge, rebase or cherry-pick.',
        },
      }),
    );
  }
  return ok(ports);
}
