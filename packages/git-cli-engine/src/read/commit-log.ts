/**
 * `CommitLogCli`: `CommitLogPort` over `git log` (details tier and search), `git rev-parse`,
 * `git merge-base` and `git for-each-ref --contains`.
 */
import {
  parseOid,
  parseRefName,
  type Commit,
  type CommitSummary,
  type Oid,
  type RefName,
  type RepositoryInfo,
  type Revspec,
} from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { CommitRecordParser, FormatSpec } from '@git-averse/git-cli-parsers';
import {
  err,
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Result,
  type ResultStream,
} from '@git-averse/kernel';
import type {
  CommitLogPort,
  CommitQuery,
  CommitTextField,
  ContainingRefKind,
} from '@git-averse/ports';

import { escapeEre, validCount, validTime } from './internal/args.js';
import {
  decodeText,
  engineErr,
  engineError,
  isAbort,
  lines,
  readCommand,
  runGit,
  settledStream,
  streamParsed,
  type ReadContext,
} from './internal/context.js';

const internalRefPrefix = 'refs/git-averse/';

const containingPrefixes: Readonly<Record<ContainingRefKind, string>> = {
  branch: 'refs/heads/',
  remote: 'refs/remotes/',
  tag: 'refs/tags/',
};

function toSummary(c: Commit): CommitSummary {
  return { oid: c.oid, parents: c.parents, author: c.author, subject: c.subject };
}

/** A `^{commit}` peel of `rev` (still a revision; the builder re-validates it). */
function peeled(rev: Revspec): Revspec {
  // Appending a peel operator keeps the Revspec invariant (no leading '-', no control chars).
  return `${rev}^{commit}` as Revspec;
}

/** Client-side predicate of a search, or Err for an invalid query. */
interface SearchPlan {
  readonly build: (b: GitCommandBuilder) => GitCommandBuilder;
  /** `undefined` when every filter runs inside git (then git applies limit and skip). */
  readonly filter: ((c: Commit) => boolean) | undefined;
}

function textHaystack(c: Commit, field: CommitTextField): string {
  switch (field) {
    case 'message':
      return c.body === '' ? c.subject : `${c.subject}\n\n${c.body}`;
    case 'author':
      return `${c.author.name} <${c.author.email}>`;
    case 'committer':
      return `${c.committer.name} <${c.committer.email}>`;
  }
}

function compile(text: string, regex: boolean): Result<(s: string) => boolean> {
  if (!regex) return ok((s) => s.includes(text));
  try {
    const re = new RegExp(text);
    return ok((s) => re.test(s));
  } catch {
    // RegExp throws only SyntaxError for a bad pattern: an invalid argument, not a defect.
    return engineErr('InvalidArgument', 'search.regex', 'The search pattern is not valid.');
  }
}

/**
 * Translates a query into git options plus an optional client-side filter. The message text,
 * authors, pickaxe, paths and dates run inside git; text in author/committer fields and the
 * object id prefix are matched here (git cannot OR a header pattern with the message).
 */
function planSearch(q: CommitQuery): Result<SearchPlan> {
  const invalid =
    validCount('limit', q.limit) ??
    validCount('skip', q.skip) ??
    validTime('since', q.since) ??
    validTime('until', q.until);
  if (invalid !== undefined) return invalid;
  const prefix = q.shaPrefix?.toLowerCase();
  if (prefix !== undefined && !/^[0-9a-f]{1,64}$/.test(prefix)) {
    return engineErr('InvalidArgument', 'search.shaPrefix', 'The id prefix is not hexadecimal.');
  }
  const regex = q.grepRegex === true;
  const fields = q.textIn ?? ['message'];
  const messageOnly = fields.length === 1 && fields[0] === 'message';
  const filters: ((c: Commit) => boolean)[] = [];
  if (q.text !== undefined) {
    const test = compile(q.text, regex);
    if (!test.ok) return test;
    if (!messageOnly) {
      const match = test.value;
      filters.push((c) => fields.some((f) => match(textHaystack(c, f))));
    }
  }
  if (q.pickaxe?.regex === true && !compile(q.pickaxe.text, true).ok) {
    return engineErr('InvalidArgument', 'search.regex', 'The search pattern is not valid.');
  }
  for (const a of q.authors ?? []) {
    if (!compile(a, true).ok) {
      return engineErr('InvalidArgument', 'search.regex', 'The search pattern is not valid.');
    }
  }
  if (prefix !== undefined) filters.push((c) => c.oid.startsWith(prefix));
  const filter = filters.length === 0 ? undefined : (c: Commit) => filters.every((f) => f(c));

  const build = (start: GitCommandBuilder): GitCommandBuilder => {
    let b = start;
    // Patterns are extended regular expressions (fixed text is escaped), like JS RegExp.
    b = b.flag('--extended-regexp');
    if (q.text !== undefined && messageOnly) {
      b = b.opt('--grep', regex ? q.text : escapeEre(q.text));
    }
    for (const a of q.authors ?? []) b = b.opt('--author', a);
    if (q.pickaxe !== undefined) b = b.opt(q.pickaxe.regex === true ? '-G' : '-S', q.pickaxe.text);
    if (q.since !== undefined) b = b.opt('--since', `@${String(q.since)}`);
    if (q.until !== undefined) b = b.opt('--until', `@${String(q.until)}`);
    if (filter === undefined) {
      if (q.limit !== undefined) b = b.opt('--max-count', String(q.limit));
      if (q.skip !== undefined && q.skip > 0) b = b.opt('--skip', String(q.skip));
    }
    if (q.refs === 'all') {
      // `--exclude` applies to the next `--all`: internal refs never seed a search.
      b = b.opt('--exclude', `${internalRefPrefix}*`).flag('--all');
    } else if (q.refs === undefined || q.refs.length === 0) {
      b = b.rev(headRev);
    } else {
      for (const r of q.refs) b = b.rev(r);
    }
    return b.pathspecs(q.paths ?? []);
  };
  return ok({ build, filter });
}

// 'HEAD' satisfies the Revspec invariant.
const headRev = 'HEAD' as Revspec;

/**
 * Commit details, search and ancestry.
 *
 * - `commit`/`commits`: one `git log --no-walk=unsorted --stdin` for any number of ids (no argv
 *   length limit); missing ids are identified through the object pool (`NotFound` names the
 *   first one, as does a non-commit id).
 * - `search`: `git log --date-order` with `--grep`/`--author`/`-S`/`-G`/dates/paths, see
 *   {@link planSearch}; an unborn HEAD searched by default is an empty result.
 * - `revParse`: `rev-parse --verify -q <rev>^{commit}` (`UnknownRevision` on exit 1).
 * - `mergeBase` / `isAncestor`: `merge-base [--is-ancestor]` (exit 1 is `null` / false).
 * - `containingRefs`: `for-each-ref --contains` (full names; symbolic refs and `refs/git-averse/*`
 *   skipped).
 */
export class CommitLogCli implements CommitLogPort {
  readonly #ctx: ReadContext;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
  }

  async commit(repo: RepositoryInfo, oid: Oid, o?: CallOptions): AsyncResult<Commit> {
    const r = await this.commits(repo, [oid], o);
    if (!r.ok) return r;
    const c = r.value[0];
    return c === undefined
      ? engineErr('NotFound', 'commit.missing', 'The commit {oid} does not exist.', { oid })
      : ok(c);
  }

  async commits(
    repo: RepositoryInfo,
    oids: readonly Oid[],
    o?: CallOptions,
  ): AsyncResult<readonly Commit[]> {
    for (const oid of oids) {
      const valid = typeof oid === 'string' ? parseOid(oid) : parseOid('');
      if (!valid.ok) return valid;
    }
    if (oids.length === 0) return ok([]);
    const wanted = oids.map((x) => x.toLowerCase());
    const b = readCommand(this.#ctx, repo)
      .config('log.showSignature', 'false')
      .sub('log')
      .flag('--no-walk=unsorted')
      .flag('-z')
      .opt('--format', FormatSpec.commitFull(this.#ctx.caps, { signatures: false }).format)
      .flag('--stdin')
      .stdin(`${[...new Set(wanted)].join('\n')}\n`);
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) {
      if (isAbort(run.error)) return run;
      return this.#firstMissing(repo, wanted, run.error, o);
    }
    const parsed = new CommitRecordParser({ signatures: false }).parseAll(run.value.stdout);
    if (!parsed.ok) return parsed;
    const byOid = new Map<string, Commit>(parsed.value.map((c) => [c.oid, c]));
    const out: Commit[] = [];
    for (const oid of wanted) {
      const c = byOid.get(oid);
      if (c === undefined) return this.#firstMissing(repo, wanted, undefined, o);
      out.push(c);
    }
    return ok(out);
  }

  /** `NotFound` for the first id that is not a commit, else `fallback` (or a ParseError). */
  async #firstMissing(
    repo: RepositoryInfo,
    oids: readonly string[],
    fallback: AppError | undefined,
    o: CallOptions | undefined,
  ): AsyncResult<never> {
    const pool = this.#ctx.pool(repo);
    for (const oid of oids) {
      const info = await pool.info(oid, o);
      const missing =
        !info.ok && (info.error.code === 'NotFound' || info.error.code === 'UnknownRevision');
      if (!info.ok && !missing) return info;
      if (missing || (info.ok && info.value.type !== 'commit')) {
        return engineErr('NotFound', 'commit.missing', 'The commit {oid} does not exist.', {
          oid,
        });
      }
    }
    return err(
      fallback ?? engineError('ParseError', 'commit.unlisted', 'git did not report every commit.'),
    );
  }

  search(repo: RepositoryInfo, q: CommitQuery, o?: CallOptions): ResultStream<CommitSummary> {
    const plan = planSearch(q);
    if (!plan.ok) return settledStream(plan);
    const { build, filter } = plan.value;
    const ctx = this.#ctx;
    const defaultHead = q.refs === undefined || q.refs.length === 0;
    return streamParsed<Commit, CommitSummary>(
      ctx,
      () =>
        build(
          readCommand(ctx, repo)
            .config('log.showSignature', 'false')
            .sub('log')
            .flag('-z')
            .opt('--format', FormatSpec.commitFull(ctx.caps, { signatures: false }).format)
            .flag('--date-order'),
        ).tryBuild(),
      new CommitRecordParser({ signatures: false }),
      {
        map: (c) => (filter === undefined || filter(c) ? toSummary(c) : undefined),
        ...(filter !== undefined && q.skip !== undefined ? { skip: q.skip } : {}),
        ...(filter !== undefined && q.limit !== undefined ? { limit: q.limit } : {}),
        // An unborn HEAD has no history: an empty result, not an unknown revision.
        onGitError: (e, delivered) =>
          defaultHead && delivered === 0 && e.code === 'UnknownRevision'
            ? ok({ count: 0, partial: false })
            : undefined,
      },
      o,
    );
  }

  async revParse(repo: RepositoryInfo, rev: Revspec, o?: CallOptions): AsyncResult<Oid> {
    const b = readCommand(this.#ctx, repo)
      .sub('rev-parse')
      .flag('--verify')
      .flag('-q')
      .rev(peeled(rev))
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) return run;
    const text = decodeText(run.value.stdout).trim();
    if (run.value.exitCode === 1 || text === '') {
      return engineErr('UnknownRevision', 'revParse.unknown', 'Unknown revision {rev}.', { rev });
    }
    return parseOid(text);
  }

  async mergeBase(
    repo: RepositoryInfo,
    a: Revspec,
    b: Revspec,
    o?: CallOptions,
  ): AsyncResult<Oid | null> {
    const cmd = readCommand(this.#ctx, repo)
      .sub('merge-base')
      .rev(peeled(a))
      .rev(peeled(b))
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, cmd, o);
    if (!run.ok) return run;
    const text = decodeText(run.value.stdout).trim();
    if (run.value.exitCode === 1 || text === '') return ok(null);
    return parseOid(text);
  }

  async isAncestor(
    repo: RepositoryInfo,
    a: Revspec,
    b: Revspec,
    o?: CallOptions,
  ): AsyncResult<boolean> {
    const cmd = readCommand(this.#ctx, repo)
      .sub('merge-base')
      .flag('--is-ancestor')
      .rev(peeled(a))
      .rev(peeled(b))
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, cmd, o);
    return run.ok ? ok(run.value.exitCode === 0) : run;
  }

  async containingRefs(
    repo: RepositoryInfo,
    oid: Oid,
    kind: ContainingRefKind,
    o?: CallOptions,
  ): AsyncResult<readonly RefName[]> {
    const valid = typeof oid === 'string' ? parseOid(oid) : parseOid('');
    if (!valid.ok) return valid;
    const prefix = containingPrefixes[kind];
    if (typeof prefix !== 'string') {
      return engineErr('InvalidArgument', 'containing.kind', 'Unknown ref kind.');
    }
    const cmd = readCommand(this.#ctx, repo)
      .sub('for-each-ref')
      .opt('--format', '%(refname)%00%(symref)')
      .opt('--contains', valid.value)
      .arg(prefix);
    const run = await runGit(this.#ctx, cmd, o);
    if (!run.ok) return run;
    const out: RefName[] = [];
    for (const line of lines(decodeText(run.value.stdout))) {
      const [name = '', symref = ''] = line.split('\0');
      if (symref !== '' || name.startsWith(internalRefPrefix)) continue;
      const ref = parseRefName(name);
      if (ref.ok) out.push(ref.value);
    }
    return ok(out);
  }
}
