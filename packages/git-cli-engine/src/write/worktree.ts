/** `WorktreeCli`: linked worktrees (F-066). */
import type { RepoPath, RepositoryInfo, Worktree } from '@git-averse/domain';
import { WorktreeListParser } from '@git-averse/git-cli-parsers';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { WorktreeAddOptions, WorktreePort } from '@git-averse/ports';

import {
  engineError,
  invalidArgument,
  shortName,
  type Refinement,
  type WriteContext,
} from './internal/context.js';

const worktreeRules: readonly Refinement[] = [
  {
    id: 'worktreeDirty',
    pattern: /contains modified or untracked files, use --force to delete it/,
    code: 'UnstagedChanges',
    fallback: 'The worktree has local changes.',
  },
  {
    id: 'worktreeLocked',
    pattern: /^fatal: cannot (?:remove|move) a locked working tree/m,
    code: 'PreconditionFailed',
    reason: 'locked',
    fallback: 'The worktree is locked.',
  },
  {
    id: 'worktreeAlreadyLocked',
    pattern: /^fatal: '[^']*' is already locked/m,
    code: 'PreconditionFailed',
    reason: 'alreadyLocked',
    fallback: 'The worktree is already locked.',
  },
  {
    id: 'worktreeNotLocked',
    pattern: /^fatal: '[^']*' is not locked/m,
    code: 'PreconditionFailed',
    reason: 'notLocked',
    fallback: 'The worktree is not locked.',
  },
  {
    id: 'worktreeMain',
    pattern: /^fatal: '[^']*' is a main working tree/m,
    code: 'PreconditionFailed',
    reason: 'mainWorktree',
    fallback: 'The main worktree cannot be removed or locked.',
  },
  {
    id: 'worktreePathExists',
    pattern: /^fatal: '[^']*' already exists/m,
    code: 'PreconditionFailed',
    reason: 'alreadyExists',
    fallback: 'The worktree path already exists.',
    from: ['GitFailed', 'PreconditionFailed'],
  },
];

/** Git CLI implementation of {@link WorktreePort}. */
export class WorktreeCli implements WorktreePort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  #checkPath(path: string): Result<string> {
    if (typeof path !== 'string' || path.includes('\0') || !this.#ctx.path.isAbsolute(path)) {
      return err(invalidArgument('worktreePath', 'A worktree path must be absolute.'));
    }
    return ok(path);
  }

  /** `git worktree list --porcelain -z`, main worktree first. */
  async list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Worktree[]> {
    const r = await this.#ctx.run(
      this.#ctx.git(repo).sub('worktree list').flag('--porcelain').flag('-z'),
      o,
    );
    if (!r.ok) return r;
    return new WorktreeListParser().parseAll(r.value.stdout);
  }

  /** The canonical form of a path for comparisons (real path when it exists). */
  async #canonical(path: string, o?: CallOptions): Promise<string> {
    const real = await this.#ctx.fs.realpath(path, o);
    const p = real.ok ? real.value : this.#ctx.path.resolve(path);
    return this.#ctx.deps.installation.platform === 'linux' ? p : p.toLowerCase();
  }

  async #find(repo: RepositoryInfo, path: string, o?: CallOptions): AsyncResult<Worktree> {
    const all = await this.list(repo, o);
    if (!all.ok) return all;
    const wanted = await this.#canonical(path, o);
    for (const w of all.value) {
      if ((await this.#canonical(w.path, o)) === wanted) return ok(w);
    }
    return err(
      engineError('NotFound', 'worktreeMissing', 'No worktree at {path}.', { path }, { path }),
    );
  }

  /**
   * `git worktree add [-f] [--detach] [-b <new>] <path> [<branch>|<commitish>]`.
   *
   * @returns the new worktree as `list` reports it.
   */
  async add(
    repo: RepositoryInfo,
    opts: WorktreeAddOptions,
    o?: CallOptions,
  ): AsyncResult<Worktree> {
    const path = this.#checkPath(opts.path);
    if (!path.ok) return path;
    if (opts.branch !== undefined && opts.newBranch !== undefined) {
      return err(invalidArgument('worktreeBranches', 'Give either an existing or a new branch.'));
    }
    if (opts.detach === true && (opts.branch !== undefined || opts.newBranch !== undefined)) {
      return err(invalidArgument('worktreeDetachBranch', 'A detached worktree has no branch.'));
    }
    let b = this.#ctx.git(repo).sub('worktree add').flag('-q');
    if (opts.force === true) b = b.flag('-f');
    if (opts.detach === true) b = b.flag('--detach');
    if (opts.newBranch !== undefined) {
      const created = shortName(opts.newBranch, 'refs/heads/');
      if (!created.ok) return created;
      b = b.opt('-b', created.value);
    }
    b = b.arg(path.value);
    if (opts.branch !== undefined) {
      const existing = shortName(opts.branch, 'refs/heads/');
      if (!existing.ok) return existing;
      b = b.arg(existing.value);
    } else if (opts.commitish !== undefined) {
      b = b.rev(opts.commitish);
    }
    const r = await this.#ctx.exec(b, o, worktreeRules);
    if (!r.ok) return r;
    return this.#find(repo, path.value, o);
  }

  /** `git worktree remove [--force] <path>`. */
  async remove(
    repo: RepositoryInfo,
    path: RepoPath,
    opts: { readonly force: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    const p = this.#checkPath(path);
    if (!p.ok) return p;
    let b = this.#ctx.git(repo).sub('worktree remove');
    if (opts.force) b = b.flag('--force');
    return this.#ctx.exec(b.arg(p.value), o, worktreeRules);
  }

  /** `git worktree lock [--reason <reason>] <path>`. */
  async lock(
    repo: RepositoryInfo,
    path: RepoPath,
    reason?: string,
    o?: CallOptions,
  ): AsyncResult<void> {
    const p = this.#checkPath(path);
    if (!p.ok) return p;
    let b = this.#ctx.git(repo).sub('worktree lock');
    if (reason !== undefined && reason !== '') b = b.opt('--reason', reason);
    return this.#ctx.exec(b.arg(p.value), o, worktreeRules);
  }

  /** `git worktree unlock <path>`. */
  async unlock(repo: RepositoryInfo, path: RepoPath, o?: CallOptions): AsyncResult<void> {
    const p = this.#checkPath(path);
    if (!p.ok) return p;
    return this.#ctx.exec(
      this.#ctx.git(repo).sub('worktree unlock').arg(p.value),
      o,
      worktreeRules,
    );
  }

  /** `git worktree prune`. */
  prune(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void> {
    return this.#ctx.exec(this.#ctx.git(repo).sub('worktree prune'), o);
  }
}
