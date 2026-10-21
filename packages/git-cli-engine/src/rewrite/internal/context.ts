/**
 * Shared plumbing of the rewrite engine: dependencies, command construction and execution with
 * local stderr refinement, and the state reading that turns a finished or stopped git command
 * into an outcome (State machine: none → in progress → stopped / completed).
 */
import { posix, win32 } from 'node:path';

import type {
  Oid,
  RepoRelativePath,
  RepositoryInfo,
  RepositoryOperationState,
  Revspec,
} from '@git-averse/domain';
import {
  GitCommandBuilder,
  type CatFileBatchPool,
  type GitInstallation,
  type GitOutput,
  type GitRunner,
} from '@git-averse/git-cli-exec';
import { OperationStateReader } from '@git-averse/git-cli-parsers';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type ErrorCode,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, ProcessSpawnerPort } from '@git-averse/ports';

import {
  aborted,
  oidFromOutput,
  refine,
  stderrOf,
  text,
  withoutSignal,
  type Refinement,
} from '../../write/internal/context.js';
import { SequenceEditorBridge } from '../bridge.js';
import { parseUnmerged } from '../parse.js';
import type { ConflictEntry, StopReason, StoppedOutcome } from '../types.js';

export { aborted, oidFromOutput, refine, stderrOf, text, withoutSignal, type Refinement };

/** Dependencies of {@link createGitCliRewriteEngine}. */
export interface GitCliRewriteEngineDeps {
  readonly installation: GitInstallation;
  /** A `GitExecutor`, or any decorated `GitRunner` around one. */
  readonly executor: GitRunner;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /**
   * Creates the object pool of a worktree (stage contents and merge-tool files). Called at most
   * once per repository id and git directory; the engine disposes the pools it obtained.
   */
  readonly pool: (repo: RepositoryInfo) => CatFileBatchPool;
  /** Starts external merge tools; without it `mergeTool.launch` returns `Unsupported`. */
  readonly spawner?: ProcessSpawnerPort;
}

/** `InvalidArgument` raised by the engine before git runs. */
export function invalidArgument(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: `error.rewrite.${key}`,
      fallback,
      ...(params === undefined ? {} : { params }),
    },
  });
}

/** An error of `code` raised by the engine itself. */
export function engineError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: Readonly<Record<string, unknown>>,
  params?: Readonly<Record<string, string | number>>,
): AppError {
  return AppError.create({
    code,
    message: {
      key: `error.rewrite.${key}`,
      fallback,
      ...(params === undefined ? {} : { params }),
    },
    ...(details === undefined ? {} : { details }),
  });
}

/**
 * Refinements shared by every command that may meet an unresolved index: git refuses to start
 * (nothing changed), which must not be read as "stopped with conflicts".
 */
export const unmergedRefusal: Refinement = {
  id: 'unmergedRefusal',
  pattern:
    /you need to resolve your current index first|^error: (?:Merging|Cherry-picking|Reverting|Committing|Pulling) is not possible because you have unmerged files|^fatal: Exiting because of an unresolved conflict|^error: you have staged changes in your working tree/m,
  code: 'Conflict',
  reason: 'unresolvedConflicts',
  fallback: 'Resolve the conflicted files first.',
  from: ['Conflict', 'GitFailed'],
};

/** Error codes that mean git refused before changing anything. */
const refusalCodes: ReadonlySet<ErrorCode> = new Set<ErrorCode>([
  'InvalidArgument',
  'OperationInProgress',
  'NotARepository',
  'GitVersionUnsupported',
]);

/** A command's settled state: finished, or stopped part-way. */
export type Settled =
  | { readonly kind: 'done'; readonly output: GitOutput; readonly head: Oid | null }
  | { readonly kind: 'stopped'; readonly outcome: StoppedOutcome };

/** A stable key of an operation state (to compare before and after a command). */
export function stateKey(s: RepositoryOperationState): string {
  return JSON.stringify(s);
}

function inProgress(s: RepositoryOperationState): boolean {
  return s.kind !== 'none' && s.kind !== 'bisect';
}

const execFailed = /^warning: execution failed: /m;
const hookRefused = /^Not committing merge; use 'git commit' to complete the merge\./m;
const nowEmpty =
  /The previous (?:cherry-pick|commit) is now empty|^nothing to commit|--allow-empty/m;

/** The runtime shared by every port of the rewrite engine. */
export class RewriteContext {
  readonly deps: GitCliRewriteEngineDeps;
  readonly bridge: SequenceEditorBridge;
  readonly #opState: OperationStateReader;
  readonly #pools = new Map<string, CatFileBatchPool>();

  constructor(deps: GitCliRewriteEngineDeps) {
    this.deps = deps;
    this.#opState = new OperationStateReader(deps.fs);
    this.bridge = new SequenceEditorBridge({
      fs: deps.fs,
      platform: deps.installation.platform,
      logger: deps.logger,
    });
  }

  get fs(): FileSystemPort {
    return this.deps.fs;
  }

  get logger(): Logger {
    return this.deps.logger;
  }

  /** Native path functions of the host platform. */
  get path(): typeof posix {
    return this.deps.installation.platform === 'win32' ? win32 : posix;
  }

  /** The object pool of `repo` (created on first use, one per worktree). */
  pool(repo: RepositoryInfo): CatFileBatchPool {
    const key = `${repo.id}\0${repo.gitDir}`;
    let p = this.#pools.get(key);
    if (p === undefined) {
      p = this.deps.pool(repo);
      this.#pools.set(key, p);
    }
    return p;
  }

  /** Disposes every pool obtained so far; never rejects. */
  async disposePools(): Promise<void> {
    const all = [...this.#pools.values()];
    this.#pools.clear();
    await Promise.all(
      all.map(async (p) => {
        try {
          await p.dispose();
        } catch (e: unknown) {
          this.logger.warn('rewriteEngine.pool.disposeFailed', { error: String(e) });
        }
      }),
    );
  }

  /** A command builder for `repo`. */
  git(repo: RepositoryInfo): GitCommandBuilder {
    return GitCommandBuilder.for(repo, this.deps.installation);
  }

  /** Runs a built command, refining a generic failure with `rules`. */
  async run(
    b: GitCommandBuilder,
    o?: CallOptions,
    rules: readonly Refinement[] = [],
  ): AsyncResult<GitOutput> {
    const stop = aborted(o);
    if (stop !== undefined) return stop;
    const r = await this.deps.executor.run(b.build(), o);
    if (r.ok || rules.length === 0) return r;
    return err(refine(r.error, rules));
  }

  /** The commit HEAD points at, or `null` when HEAD is unborn. */
  async headOid(repo: RepositoryInfo, o?: CallOptions): AsyncResult<Oid | null> {
    const r = await this.run(
      this.git(repo)
        .sub('rev-parse')
        .flag('-q')
        .flag('--verify')
        // A fixed, valid revision expression.
        .rev('HEAD^{commit}' as Revspec)
        .expectExit(0, 1),
      o,
    );
    if (!r.ok) return r;
    if (r.value.exitCode !== 0) return ok(null);
    return oidFromOutput(r.value, 'rev-parse');
  }

  /** The operation in progress, from the state files of the worktree's git directory. */
  operationState(repo: RepositoryInfo, o?: CallOptions): AsyncResult<RepositoryOperationState> {
    return this.#opState.read(repo, o);
  }

  /** Unmerged paths (`git ls-files -u -z`), optionally limited to `paths`. */
  async conflicts(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[] | undefined,
    o?: CallOptions,
  ): AsyncResult<readonly ConflictEntry[]> {
    let b = this.git(repo).sub('ls-files').flag('-u').flag('-z').readOnly();
    if (paths !== undefined) b = b.pathspecs(paths.map((path) => ({ path })));
    const r = await this.run(b, o);
    if (!r.ok) return r;
    return parseUnmerged(r.value.stdout);
  }

  /** A file under the worktree's git directory. */
  gitDirFile(repo: RepositoryInfo, ...parts: string[]): string {
    return this.path.join(repo.gitDir, ...parts);
  }

  /**
   * Turns a finished rewrite command into its settled state. `before` is the operation state
   * before a command that starts an operation; it is absent for continue/skip, which act on the
   * operation in progress.
   *
   * - A refusal (`InvalidArgument`, `OperationInProgress`, unresolved index …) stays an error.
   * - Otherwise, when git left an operation in progress that was not there before, or unmerged
   *   paths, the command stopped part-way: Ok with a {@link StoppedOutcome}.
   * - A failure that changed nothing stays an error; a success is `done`.
   *
   * The state is read without the caller's signal: the command already ran, and its effect
   * must be reported.
   */
  async settle(
    repo: RepositoryInfo,
    result: Result<GitOutput>,
    before: RepositoryOperationState | undefined,
    o?: CallOptions,
  ): AsyncResult<Settled> {
    if (
      !result.ok &&
      (refusalCodes.has(result.error.code) || result.error.details['matcher'] === 'unmergedRefusal')
    ) {
      return result;
    }
    const q = withoutSignal(o);
    const after = await this.operationState(repo, q);
    if (!after.ok) return result.ok ? after : result;
    const changed = before === undefined || stateKey(before) !== stateKey(after.value);
    const conflicts = await this.conflicts(repo, undefined, q);
    if (!conflicts.ok) return result.ok ? conflicts : result;
    const stopped =
      (inProgress(after.value) && changed) || (!result.ok && conflicts.value.length > 0);
    if (!stopped) {
      if (!result.ok) return result;
      const head = await this.headOid(repo, q);
      if (!head.ok) return head;
      return ok({ kind: 'done', output: result.value, head: head.value });
    }
    const head = await this.headOid(repo, q);
    if (!head.ok) return head;
    const reason = await this.#reason(repo, result, after.value, conflicts.value, q);
    return ok({
      kind: 'stopped',
      outcome: {
        status: 'stopped',
        reason,
        operation: after.value,
        conflicts: conflicts.value,
        head: head.value,
      },
    });
  }

  async #reason(
    repo: RepositoryInfo,
    result: Result<GitOutput>,
    op: RepositoryOperationState,
    conflicts: readonly ConflictEntry[],
    o?: CallOptions,
  ): Promise<StopReason> {
    if (conflicts.length > 0) return 'conflicts';
    const said = result.ok
      ? `${result.value.stderr}\n${text(result.value.stdout)}`
      : stderrOf(result.error);
    if (op.kind === 'rebase') {
      if (await this.fs.exists(this.gitDirFile(repo, 'rebase-merge', 'amend'), o)) return 'edit';
      if (execFailed.test(said)) return 'exec';
      if (result.ok) return 'break';
      if (nowEmpty.test(said)) return 'empty';
      return 'other';
    }
    if (!result.ok && hookRefused.test(said)) return 'hook';
    if (!result.ok && (result.error.code === 'NothingToCommit' || nowEmpty.test(said))) {
      return 'empty';
    }
    return 'other';
  }
}
