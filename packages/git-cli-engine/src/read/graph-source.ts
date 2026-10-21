/**
 * `GraphSourceCli`: `GraphSourcePort` over `git log -z --format=<FormatSpec.graph>`, parsed by
 * `GraphRecordParser` into columnar batches.
 */
import type { RepositoryInfo, Revspec } from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { FormatSpec, GraphRecordParser } from '@git-averse/git-cli-parsers';
import { ok, type CallOptions, type Result, type ResultStream } from '@git-averse/kernel';
import type { ColumnarBatch, GraphQuery, GraphSourcePort } from '@git-averse/ports';

import { validCount, validTime } from './internal/args.js';
import { readCommand, settledStream, streamParsed, type ReadContext } from './internal/context.js';

/** Options of {@link GraphSourceCli}. */
export interface GraphSourceOptions {
  /** Commits per batch (default: the parser's, 2048). */
  readonly batchSize?: number;
}

/**
 * Streams a revision walk:
 *
 * `git log -z --format=<graph> --topo-order|--date-order [--first-parent] [-n N] [--skip=N]
 * [--since=@T] [--until=@T] [--author=P]... --end-of-options <include>... ^<exclude>... --
 * [pathspecs]`
 *
 * An empty `include` yields an empty stream without running git. `log.showSignature` is forced
 * off so no signature text can enter the record stream.
 */
export class GraphSourceCli implements GraphSourcePort {
  readonly #ctx: ReadContext;
  readonly #batchSize: number | undefined;

  constructor(ctx: ReadContext, opts: GraphSourceOptions = {}) {
    this.#ctx = ctx;
    this.#batchSize = opts.batchSize;
  }

  stream(repo: RepositoryInfo, q: GraphQuery, o?: CallOptions): ResultStream<ColumnarBatch> {
    const problem = validateQuery(q);
    if (problem !== undefined) return settledStream(problem);
    if (q.include.length === 0) return settledStream(ok({ count: 0, partial: false }));
    const ctx = this.#ctx;
    const parser = new GraphRecordParser({
      oidLen: repo.objectFormat === 'sha256' ? 32 : 20,
      ...(this.#batchSize === undefined ? {} : { batchSize: this.#batchSize }),
      ...(q.firstParent === true ? { firstParent: true } : {}),
    });
    return streamParsed<ColumnarBatch, ColumnarBatch>(
      ctx,
      () => graphCommand(ctx, repo, q).tryBuild(),
      parser,
      { map: (b) => b },
      o,
    );
  }
}

function validateQuery(q: GraphQuery): Result<never> | undefined {
  return (
    validCount('limit', q.limit) ??
    validCount('skip', q.skip) ??
    validTime('since', q.since) ??
    validTime('until', q.until)
  );
}

/** The argv of a graph walk (exported for argv snapshot tests). */
export function graphCommand(
  ctx: ReadContext,
  repo: RepositoryInfo,
  q: GraphQuery,
): GitCommandBuilder {
  let b = readCommand(ctx, repo)
    .config('log.showSignature', 'false')
    .sub('log')
    .flag('-z')
    .opt('--format', FormatSpec.graph(ctx.caps).format)
    .flag(q.order === 'date' ? '--date-order' : '--topo-order');
  if (q.firstParent === true) b = b.flag('--first-parent');
  if (q.limit !== undefined) b = b.opt('--max-count', String(q.limit));
  if (q.skip !== undefined && q.skip > 0) b = b.opt('--skip', String(q.skip));
  if (q.since !== undefined) b = b.opt('--since', `@${String(q.since)}`);
  if (q.until !== undefined) b = b.opt('--until', `@${String(q.until)}`);
  // Author patterns are extended regular expressions, like the in-memory model's.
  if ((q.authors ?? []).length > 0) b = b.flag('--extended-regexp');
  for (const a of q.authors ?? []) b = b.opt('--author', a);
  for (const r of q.include) b = b.rev(r);
  // '^' + a revision is still a revision; the builder re-validates it.
  for (const r of q.exclude) b = b.rev(`^${r}` as Revspec);
  return b.pathspecs(q.paths ?? []);
}
