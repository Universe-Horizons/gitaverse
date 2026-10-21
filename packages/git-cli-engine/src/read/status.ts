/**
 * `StatusCli`: `StatusPort` over `git status --porcelain=v2 -z` plus the operation-state files.
 */
import type { RepositoryInfo, WorkingTreeStatus } from '@git-averse/domain';
import { OperationStateReader, StatusV2Parser } from '@git-averse/git-cli-parsers';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { StatusOptions, StatusPort } from '@git-averse/ports';

import {
  abortedResult,
  decodeText,
  engineErr,
  lines,
  readCommand,
  runGit,
  type ReadContext,
} from './internal/context.js';

const untrackedModes: ReadonlySet<string> = new Set(['all', 'normal', 'no']);

/**
 * Working-tree status.
 *
 * `git status --porcelain=v2 -z --branch --show-stash --renames --untracked-files=<mode>
 * [--ignored] -- [pathspecs]`, run read-only (`GIT_OPTIONAL_LOCKS=0`, so a held `index.lock`
 * does not block it; the executor still retries a read once on `IndexLocked`). The operation
 * state is read concurrently from the git directory. A remote-tracking upstream is confirmed
 * against `git remote` only when one is reported (the porcelain format prints short names).
 *
 * @returns Err with `Unsupported` for a bare repository, `InvalidArgument` for an unknown
 *   untracked mode.
 */
export class StatusCli implements StatusPort {
  readonly #ctx: ReadContext;
  readonly #opState: OperationStateReader;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
    this.#opState = new OperationStateReader(ctx.fs);
  }

  async status(
    repo: RepositoryInfo,
    opts: StatusOptions,
    o?: CallOptions,
  ): AsyncResult<WorkingTreeStatus> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    if (repo.isBare || repo.worktree === null) {
      return engineErr(
        'Unsupported',
        'status.bare',
        'A bare repository has no working tree status.',
      );
    }
    if (!untrackedModes.has(opts.untracked)) {
      return engineErr('InvalidArgument', 'status.untracked', 'Unknown untracked-files mode.');
    }
    let b = readCommand(this.#ctx, repo)
      .sub('status')
      .flag('--porcelain=v2')
      .flag('-z')
      .flag('--branch')
      .flag('--show-stash')
      .flag('--renames')
      .flag(`--untracked-files=${opts.untracked}`);
    if (opts.ignored === true) b = b.flag('--ignored');
    b = b.pathspecs(opts.paths ?? []);
    const [run, operation] = await Promise.all([
      runGit(this.#ctx, b, o),
      this.#opState.read(repo, o),
    ]);
    if (!run.ok) return run;
    if (!operation.ok) return operation;
    const parser = new StatusV2Parser();
    let parsed = parser.parseAll(run.value.stdout, { untrackedMode: opts.untracked });
    if (!parsed.ok) return parsed;
    if (parsed.value.upstream?.ref.startsWith('refs/remotes/') === true) {
      // Without remote names a local upstream such as `feature/x` would read as remote-tracking.
      const remotes = await runGit(this.#ctx, readCommand(this.#ctx, repo).sub('remote'), o);
      if (!remotes.ok) return remotes;
      parsed = new StatusV2Parser().parseAll(run.value.stdout, {
        untrackedMode: opts.untracked,
        remotes: lines(decodeText(remotes.value.stdout)),
      });
      if (!parsed.ok) return parsed;
    }
    return ok({ ...parsed.value, operation: operation.value });
  }
}
