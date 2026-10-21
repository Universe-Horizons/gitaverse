/**
 * `FileHistoryCli`: `FileHistoryPort` over `git log -z --name-status [--follow] -- <path>`.
 */
import type {
  FileHistoryEntry,
  RepoRelativePath,
  RepositoryInfo,
  Revspec,
} from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { FileHistoryParser, FormatSpec } from '@git-averse/git-cli-parsers';
import { ok, type CallOptions, type ResultStream } from '@git-averse/kernel';
import type { FileHistoryOptions, FileHistoryPort } from '@git-averse/ports';

import { validCount } from './internal/args.js';
import {
  engineErr,
  readCommand,
  settledStream,
  streamParsed,
  type ReadContext,
} from './internal/context.js';

// 'HEAD' satisfies the Revspec invariant.
const headRev = 'HEAD' as Revspec;

/**
 * Commits that touched one file, newest first, each with the file's name at that commit.
 *
 * `git log -z --name-status --format=<fileHistory> [--follow -M] [-n N] [--skip=N]
 * --end-of-options <since|HEAD> -- <path>`; with `--follow`, limit and skip are applied to the
 * produced entries instead (git counts them before following). Merges without a name-status entry produce no
 * entry. Starting from an unborn HEAD yields an empty history.
 */
export class FileHistoryCli implements FileHistoryPort {
  readonly #ctx: ReadContext;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
  }

  history(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    opts: FileHistoryOptions,
    o?: CallOptions,
  ): ResultStream<FileHistoryEntry> {
    const bad = validCount('limit', opts.limit) ?? validCount('skip', opts.skip);
    if (bad !== undefined) return settledStream(bad);
    if (typeof path !== 'string' || path === '') {
      return settledStream(engineErr('InvalidArgument', 'history.path', 'A path is required.'));
    }
    const ctx = this.#ctx;
    return streamParsed<FileHistoryEntry, FileHistoryEntry>(
      ctx,
      () => fileHistoryCommand(ctx, repo, path, opts).tryBuild(),
      new FileHistoryParser(),
      {
        map: (e) => e,
        // git applies --skip (and, in some versions, -n) before the --follow filtering, so with
        // follow both are applied here to the entries actually produced.
        ...(opts.follow && opts.skip !== undefined ? { skip: opts.skip } : {}),
        ...(opts.follow && opts.limit !== undefined ? { limit: opts.limit } : {}),
        onGitError: (e, delivered) =>
          opts.since === undefined && delivered === 0 && e.code === 'UnknownRevision'
            ? ok({ count: 0, partial: false })
            : undefined,
      },
      o,
    );
  }
}

/** The argv of a file history walk. */
export function fileHistoryCommand(
  ctx: ReadContext,
  repo: RepositoryInfo,
  path: RepoRelativePath,
  opts: FileHistoryOptions,
): GitCommandBuilder {
  let b = readCommand(ctx, repo)
    .config('log.showSignature', 'false')
    .sub('log')
    .flag('-z')
    .flag('--name-status')
    .opt('--format', FormatSpec.fileHistory(ctx.caps).format);
  if (opts.follow) {
    b = b.flag('--follow').flag('--find-renames');
  } else {
    if (opts.limit !== undefined) b = b.opt('--max-count', String(opts.limit));
    if (opts.skip !== undefined && opts.skip > 0) b = b.opt('--skip', String(opts.skip));
  }
  return b.rev(opts.since ?? headRev).pathspecs([{ path }]);
}
