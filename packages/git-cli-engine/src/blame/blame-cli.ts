/** `BlameCli`: `BlamePort` over `git blame --porcelain`, streamed and parsed incrementally. */
import type { RepoRelativePath, RepositoryInfo, Revspec } from '@git-averse/domain';
import { parseRevspec } from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import type { AsyncResult, CallOptions, ResultStream } from '@git-averse/kernel';
import { ok } from '@git-averse/kernel';

import {
  decodeText,
  engineErr,
  readCommand,
  runGit,
  settledStream,
  streamParsed,
  type ReadContext,
} from '../read/internal/context.js';

import { BlamePorcelainParser } from './porcelain-parser.js';
import type { BlameHunk, BlameOptions, BlamePort } from './types.js';

/** Upper bound for the `rev-parse` output that resolves a revision (a 64 digit id plus LF). */
const resolveMaxBytes = 4096;
const fullOid = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;

/**
 * The argv of a blame: `blame --porcelain [-w] [-M] [-C] <rev> -- <path>`.
 *
 * `blame` does not understand `--end-of-options`, so the builder omits it; revisions cannot
 * start with `-` (the `Revspec` brand) and the path comes after `--`.
 */
export function blameCommand(
  ctx: ReadContext,
  repo: RepositoryInfo,
  rev: Revspec,
  path: RepoRelativePath,
  opts: BlameOptions,
): GitCommandBuilder {
  let b = readCommand(ctx, repo).sub('blame').flag('--porcelain');
  if (opts.ignoreWhitespace === true) b = b.flag('-w');
  if (opts.moves === true) b = b.flag('-M');
  if (opts.copies === true) b = b.flag('-C');
  return b.rev(rev).pathspecs([{ path }]);
}

/** Blame without caching; see {@link CachingBlamePort} for the cached form. */
export class BlameCli implements BlamePort {
  readonly #ctx: ReadContext;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
  }

  blame(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    opts: BlameOptions,
    o?: CallOptions,
  ): ResultStream<BlameHunk> {
    if (typeof path !== 'string' || path === '') {
      return settledStream(engineErr('InvalidArgument', 'blame.path', 'A path is required.'));
    }
    const ctx = this.#ctx;
    return streamParsed<BlameHunk, BlameHunk>(
      ctx,
      () => blameCommand(ctx, repo, rev, path, opts).tryBuild(),
      new BlamePorcelainParser(),
      { map: (h) => h },
      o,
    );
  }

  /**
   * Resolves `rev` to the id of the commit it names (`rev-parse --verify <rev>^{commit}`), so a
   * result can be cached against an immutable key. A full object id is returned unchanged
   * without running git (a missing or non-commit id then fails in the blame itself).
   */
  async resolve(repo: RepositoryInfo, rev: Revspec, o?: CallOptions): AsyncResult<Revspec> {
    if (typeof rev === 'string' && fullOid.test(rev)) return ok(rev);
    const peeled = parseRevspec(`${String(rev)}^{commit}`);
    if (!peeled.ok) return peeled;
    const out = await runGit(
      this.#ctx,
      readCommand(this.#ctx, repo).sub('rev-parse').flag('--verify').rev(peeled.value),
      o,
      resolveMaxBytes,
    );
    if (!out.ok) return out;
    const text = decodeText(out.value.stdout).trim();
    if (!fullOid.test(text)) {
      return engineErr('ParseError', 'blame.resolve', 'git did not print a commit id.');
    }
    return parseRevspec(text);
  }
}
