/**
 * `DiscoveryCli`: `RepositoryDiscoveryPort` over `git rev-parse`, `git symbolic-ref`,
 * `git init` and the operation-state files.
 */
import { posix, win32 } from 'node:path';

import {
  parseRefName,
  type HeadState,
  type RepositoryInfo,
  type RepositoryOperationState,
  type Revspec,
} from '@git-averse/domain';
import { OperationStateReader, RevParseParser } from '@git-averse/git-cli-parsers';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { InitOptions, RepositoryDiscoveryPort } from '@git-averse/ports';

import {
  abortedResult,
  decodeText,
  engineErr,
  lines,
  readCommand,
  runGit,
  writeCommand,
  type ReadContext,
} from './internal/context.js';

/**
 * The flags of {@link RevParseParser.args} between `rev-parse` and the trailing `HEAD`, with
 * `--git-dir` replaced by `--absolute-git-dir`: the command builder refuses `--git-dir` (as the
 * global option it would redirect the repository), and under `--path-format=absolute` both
 * print the same line.
 */
const revParseFlags = RevParseParser.args
  .slice(1, -1)
  .map((f) => (f === '--git-dir' ? '--absolute-git-dir' : f)) as readonly `-${string}`[];
// (Every entry between the subcommand and `HEAD` is an option: it starts with `-`.)

/** `HEAD` as a revision. */
// 'HEAD' satisfies the Revspec invariant (non-empty, no leading '-', no control characters).
const headRev = 'HEAD' as Revspec;

function isWindowsPath(p: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(p) || p.startsWith('\\\\');
}

function isAbsolutePath(p: string): boolean {
  return p.startsWith('/') || isWindowsPath(p);
}

function parentDir(p: string): string {
  return isWindowsPath(p) ? win32.dirname(p) : posix.dirname(p);
}

/** Repository facts without the `head` the parser adds. */
function infoOf(r: RepositoryInfo): RepositoryInfo {
  return {
    id: r.id,
    worktree: r.worktree,
    gitDir: r.gitDir,
    commonDir: r.commonDir,
    isBare: r.isBare,
    isShallow: r.isShallow,
    objectFormat: r.objectFormat,
  };
}

/**
 * Discovery, HEAD and operation state.
 *
 * - `discover(path)`: `path` must be absolute; a file is resolved through its directory.
 *   `NotFound` for a missing path, `NotARepository` outside a repository.
 * - `head(repo)`: rev-parse + symbolic-ref in the repository's worktree (git dir when bare).
 * - `operationState(repo)`: read from the state files of `repo.gitDir` (no process).
 * - `init(path, opts)`: `git init`; the only method of this port that writes.
 */
export class DiscoveryCli implements RepositoryDiscoveryPort {
  readonly #ctx: ReadContext;
  readonly #opState: OperationStateReader;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
    this.#opState = new OperationStateReader(ctx.fs);
  }

  async discover(path: string, o?: CallOptions): AsyncResult<RepositoryInfo> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    if (typeof path !== 'string' || path === '' || path.includes('\0') || !isAbsolutePath(path)) {
      return engineErr(
        'InvalidArgument',
        'discover.path',
        'A repository path must be an absolute path.',
      );
    }
    const st = await this.#ctx.fs.stat(path, o);
    if (!st.ok) return st;
    if (st.value === null) {
      return engineErr('NotFound', 'discover.missing', 'The path {path} does not exist.', {
        path,
      });
    }
    const dir = st.value.kind === 'directory' ? path : parentDir(path);
    const probed = await this.#probe(dir, o);
    return probed.ok ? ok(infoOf(probed.value.info)) : probed;
  }

  async head(repo: RepositoryInfo, o?: CallOptions): AsyncResult<HeadState> {
    const probed = await this.#probe(repo.worktree ?? repo.gitDir, o, repo);
    return probed.ok ? ok(probed.value.head) : probed;
  }

  operationState(repo: RepositoryInfo, o?: CallOptions): AsyncResult<RepositoryOperationState> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return Promise.resolve(aborted);
    return this.#opState.read(repo, o);
  }

  async init(path: string, opts: InitOptions, o?: CallOptions): AsyncResult<RepositoryInfo> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    if (typeof path !== 'string' || path === '' || path.includes('\0') || !isAbsolutePath(path)) {
      return engineErr('InvalidArgument', 'init.path', 'A repository path must be absolute.');
    }
    let b = writeCommand(this.#ctx, null).sub('init').flag('--quiet');
    if (opts.bare === true) b = b.flag('--bare');
    if (opts.initialBranch !== undefined) {
      const name = parseRefName(`refs/heads/${opts.initialBranch}`);
      if (!name.ok || opts.initialBranch.startsWith('-')) {
        return engineErr(
          'InvalidArgument',
          'init.branch',
          'The branch name "{name}" is not valid.',
          { name: opts.initialBranch },
        );
      }
      b = b.opt('--initial-branch', opts.initialBranch);
    }
    if (opts.objectFormat !== undefined) b = b.opt('--object-format', opts.objectFormat);
    const run = await runGit(this.#ctx, b.arg(path), o);
    if (!run.ok) return run;
    return this.discover(path, o);
  }

  /** rev-parse (exit 1 for an unborn HEAD) and symbolic-ref (exit 1 when detached) in `dir`. */
  async #probe(
    dir: string,
    o: CallOptions | undefined,
    repo: RepositoryInfo | null = null,
  ): AsyncResult<{ readonly info: RepositoryInfo; readonly head: HeadState }> {
    const ctx = this.#ctx;
    let revParse = readCommand(ctx, repo).sub('rev-parse');
    for (const f of revParseFlags) revParse = revParse.flag(f);
    const [facts, symbolic] = await Promise.all([
      runGit(ctx, revParse.rev(headRev).cwd(dir).expectExit(0, 1), o),
      runGit(
        ctx,
        readCommand(ctx, repo)
          .sub('symbolic-ref')
          .flag('-q')
          .rev(headRev)
          .cwd(dir)
          .expectExit(0, 1),
        o,
      ),
    ]);
    if (!facts.ok) return facts;
    if (!symbolic.ok) return symbolic;
    const worktreeOfGitDir = this.#worktreeOfGitDir(facts.value.stdout, dir);
    if (worktreeOfGitDir !== undefined) return this.#probe(worktreeOfGitDir, o, repo);
    const parsed = new RevParseParser().parseAll(facts.value.stdout, dir, symbolic.value.stdout);
    if (!parsed.ok) return parsed;
    return ok({ info: parsed.value, head: parsed.value.head });
  }

  /**
   * Discovery that ran inside the `.git` directory of a non-bare repository (not in a work tree,
   * not bare) is redone from the worktree that owns it: the parent of a common dir named `.git`.
   * `undefined` in every other case (including when already redone from there).
   */
  #worktreeOfGitDir(stdout: Uint8Array, dir: string): string | undefined {
    const l = lines(decodeText(stdout));
    const [, commonDir = '', bare, , , inside] = l;
    if (bare !== 'false' || inside !== 'false') return undefined;
    const sep = isWindowsPath(commonDir) ? win32 : posix;
    if (sep.basename(commonDir) !== '.git') return undefined;
    const top = sep.dirname(commonDir);
    return top === dir ? undefined : top;
  }
}
