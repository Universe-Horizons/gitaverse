/**
 * `WorkingTreeCli`: staging, patches, discarding, cleaning and restoring (F-040, F-041, F-042,
 * F-045, F-046, F-051).
 */
import {
  parseRepoRelativePath,
  type RepoRelativePath,
  type RepositoryInfo,
  type Revspec,
} from '@git-averse/domain';
import { unquoteCPath } from '@git-averse/git-cli-parsers';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type {
  ApplyPatchOptions,
  CleanOptions,
  PathSelection,
  PathSides,
  Pathspec,
  WorkingTreePort,
} from '@git-averse/ports';

import { invalidArgument, text, type Refinement, type WriteContext } from './internal/context.js';

const applyRules: readonly Refinement[] = [
  {
    id: 'patchEmpty',
    pattern: /^error: No valid patches in input/m,
    code: 'InvalidArgument',
    fallback: 'The patch is empty or malformed.',
  },
  {
    id: 'patchCorrupt',
    pattern: /^error: corrupt patch at line/m,
    code: 'InvalidArgument',
    fallback: 'The patch is malformed.',
  },
  {
    id: 'patchDoesNotApply',
    pattern:
      /^error: [^\n]*: (?:does not exist in index|already exists in (?:index|working directory)|does not match index|No such file or directory)$/m,
    code: 'Conflict',
    fallback: 'The patch does not apply.',
  },
];

const addRules: readonly Refinement[] = [
  {
    id: 'pathIgnored',
    pattern: /^The following paths are ignored by one of your \.gitignore files/m,
    code: 'PreconditionFailed',
    reason: 'ignored',
    fallback: 'A path is ignored by .gitignore.',
  },
];

const encoder = new TextEncoder();
const cleanLine = /^(?:Would remove|Removing) (.*)$/;

/** Parses the `Removing x` / `Would remove x` lines of `git clean` (C-quoted when needed). */
export function parseCleanOutput(out: Uint8Array): readonly RepoRelativePath[] {
  const paths: RepoRelativePath[] = [];
  for (const line of text(out).split('\n')) {
    const m = cleanLine.exec(line.endsWith('\r') ? line.slice(0, -1) : line);
    if (m === null) continue;
    const p = parseRepoRelativePath(unquoteCPath(encoder.encode(m[1] ?? '')).path);
    if (p.ok) paths.push(p.value);
  }
  return paths;
}

/** Git CLI implementation of {@link WorkingTreePort}. */
export class WorkingTreeCli implements WorkingTreePort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /** `git add -A [-- paths]`: stages modifications, additions and deletions. */
  async stage(repo: RepositoryInfo, paths: PathSelection, o?: CallOptions): AsyncResult<void> {
    if (paths !== 'all' && paths.length === 0) return ok(undefined);
    let b = this.#ctx.git(repo).sub('add').flag('-A');
    if (paths !== 'all') b = b.pathspecs(paths);
    return this.#ctx.exec(b, o, addRules);
  }

  /**
   * `git restore --staged -- paths` (`git reset -q` for everything); in a repository without
   * commits `git rm --cached -r -q`, which removes the paths from the index.
   */
  async unstage(repo: RepositoryInfo, paths: PathSelection, o?: CallOptions): AsyncResult<void> {
    if (paths !== 'all' && paths.length === 0) return ok(undefined);
    const head = await this.#ctx.headOid(repo, o);
    if (!head.ok) return head;
    if (head.value === null) return this.#unstageUnborn(repo, paths, o);
    if (paths === 'all') return this.#ctx.exec(this.#ctx.git(repo).sub('reset').flag('-q'), o);
    return this.#ctx.exec(this.#ctx.git(repo).sub('restore').flag('--staged').pathspecs(paths), o);
  }

  #unstageUnborn(repo: RepositoryInfo, paths: PathSelection, o?: CallOptions): AsyncResult<void> {
    const specs: readonly Pathspec[] = paths === 'all' ? [{ path: '.' }] : paths;
    return this.#ctx.exec(
      this.#ctx
        .git(repo)
        .sub('rm')
        .flag('--cached')
        .flag('-r')
        .flag('-q')
        .flag('--ignore-unmatch')
        .pathspecs(specs),
      o,
    );
  }

  /** `git apply [--cached|--index] [--reverse] [--check] -` with the patch on stdin. */
  async applyPatch(
    repo: RepositoryInfo,
    patch: string,
    opts: ApplyPatchOptions,
    o?: CallOptions,
  ): AsyncResult<void> {
    if (!opts.index && !opts.worktree) {
      return err(
        invalidArgument(
          'applyTarget',
          'A patch must be applied to the index, the worktree or both.',
        ),
      );
    }
    if (patch.length === 0) {
      return err(invalidArgument('patchEmpty', 'The patch is empty.'));
    }
    let b = this.#ctx.git(repo).sub('apply');
    if (opts.index) b = b.flag(opts.worktree ? '--index' : '--cached');
    if (opts.reverse) b = b.flag('--reverse');
    if (opts.check === true) b = b.flag('--check');
    // Without a file argument git apply reads the patch from stdin.
    b = b.flag('--whitespace=nowarn').stdin(patch);
    return this.#ctx.exec(b, o, applyRules);
  }

  /**
   * Staged and worktree: `git restore --source=HEAD --staged --worktree` (unborn HEAD:
   * `git rm -f`, the paths only exist as additions); worktree only: `git restore --worktree`
   * (from the index); staged only: like {@link unstage}.
   */
  async discard(
    repo: RepositoryInfo,
    paths: readonly Pathspec[],
    opts: PathSides,
    o?: CallOptions,
  ): AsyncResult<void> {
    if (!opts.staged && !opts.worktree) {
      return err(invalidArgument('discardSides', 'Choose the staged side, the worktree or both.'));
    }
    if (paths.length === 0) return ok(undefined);
    if (!opts.worktree) return this.unstage(repo, paths, o);
    if (!opts.staged) {
      return this.#ctx.exec(
        this.#ctx.git(repo).sub('restore').flag('--worktree').pathspecs(paths),
        o,
      );
    }
    const head = await this.#ctx.headOid(repo, o);
    if (!head.ok) return head;
    if (head.value === null) {
      return this.#ctx.exec(
        this.#ctx
          .git(repo)
          .sub('rm')
          .flag('-f')
          .flag('-r')
          .flag('-q')
          .flag('--ignore-unmatch')
          .pathspecs(paths),
        o,
      );
    }
    return this.#ctx.exec(
      this.#ctx
        .git(repo)
        .sub('restore')
        .opt('--source', 'HEAD')
        .flag('--staged')
        .flag('--worktree')
        .pathspecs(paths),
      o,
    );
  }

  /** `git clean -f [-d] [-x] [-n] [-- paths]`; returns the paths git reported. */
  async clean(
    repo: RepositoryInfo,
    paths: readonly Pathspec[] | undefined,
    opts: CleanOptions,
    o?: CallOptions,
  ): AsyncResult<readonly RepoRelativePath[]> {
    if (paths?.length === 0) return ok([]);
    let b = this.#ctx.git(repo).sub('clean');
    b = opts.dryRun === true ? b.flag('-n') : b.flag('-f');
    if (opts.directories) b = b.flag('-d');
    if (opts.ignored) b = b.flag('-x');
    if (paths !== undefined) b = b.pathspecs(paths);
    const r = await this.#ctx.run(b, o);
    if (!r.ok) return r;
    return ok(parseCleanOutput(r.value.stdout));
  }

  /** `git restore --source=<rev> [--staged] [--worktree] -- paths`. */
  async restore(
    repo: RepositoryInfo,
    rev: Revspec,
    paths: readonly Pathspec[],
    opts: PathSides,
    o?: CallOptions,
  ): AsyncResult<void> {
    if (!opts.staged && !opts.worktree) {
      return err(invalidArgument('restoreSides', 'Choose the staged side, the worktree or both.'));
    }
    if (paths.length === 0) return ok(undefined);
    let b = this.#ctx.git(repo).sub('restore').opt('--source', rev);
    if (opts.staged) b = b.flag('--staged');
    if (opts.worktree) b = b.flag('--worktree');
    return this.#ctx.exec(b.pathspecs(paths), o);
  }

  /** `git rm --cached -r -q -- paths`. */
  async removeFromIndex(
    repo: RepositoryInfo,
    paths: readonly Pathspec[],
    _opts: { readonly cached: true },
    o?: CallOptions,
  ): AsyncResult<void> {
    if (paths.length === 0) return ok(undefined);
    return this.#ctx.exec(
      this.#ctx.git(repo).sub('rm').flag('--cached').flag('-r').flag('-q').pathspecs(paths),
      o,
    );
  }
}
