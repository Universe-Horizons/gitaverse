/**
 * `DiffCli`: two-phase `DiffPort` over `git diff` / `git diff-tree`: a `--raw -z --numstat`
 * summary, then unified patches per file (byte-capped) on demand.
 */
import {
  parseOid,
  type Diff,
  type DiffOptions,
  type FileDiff,
  type FileDiffSummary,
  type Oid,
  type RepoRelativePath,
  type RepositoryInfo,
  type Revspec,
} from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { DiffRawParser, UnifiedDiffParser } from '@git-averse/git-cli-parsers';
import {
  assertNever,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
  type ResultStream,
} from '@git-averse/kernel';
import type { CommitLogPort, DiffPort, DiffSpec } from '@git-averse/ports';

import { validCount } from './internal/args.js';
import {
  abortedResult,
  engineErr,
  forwardStream,
  mapLimit,
  readCommand,
  runGit,
  settledStream,
  streamParsed,
  type ReadContext,
} from './internal/context.js';

/** Object ids of the empty tree (the base of an unborn HEAD). */
export const emptyTreeOids: Readonly<Record<'sha1' | 'sha256', string>> = {
  sha1: '4b825dc642cb6eb9a060e54bf8d69288fbee4904',
  sha256: '6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321',
};

/** Concurrency of per-commit diffs in `combinedSummary` and merge (`parent: 'all'`) diffs. */
const diffConcurrency = 4;

const whitespaceFlags = {
  none: undefined,
  eol: '--ignore-space-at-eol',
  change: '--ignore-space-change',
  all: '--ignore-all-space',
} as const;

const algorithms: ReadonlySet<string> = new Set(['myers', 'minimal', 'patience', 'histogram']);

/** Diff kinds that compare the index or the working tree (`Unsupported` in a bare repository). */
const worktreeKinds: ReadonlySet<DiffSpec['kind']> = new Set<DiffSpec['kind']>([
  'worktree',
  'index',
  'head',
  'commitVsWorktree',
]);

/** One git diff invocation: the subcommand, its form flags and its revisions. */
interface DiffForm {
  readonly sub: 'diff' | 'diff-tree';
  readonly flags: readonly `-${string}`[];
  readonly revs: readonly Revspec[];
}

/**
 * How a {@link DiffSpec} is computed: one diff, or (merge with `parent: 'all'`) one diff per
 * parent whose files are intersected, with patches against the first parent.
 */
type DiffPlan =
  | { readonly kind: 'single'; readonly form: DiffForm }
  | { readonly kind: 'combined'; readonly forms: readonly [DiffForm, ...DiffForm[]] };

function rev(s: string): Revspec {
  // Callers pass `HEAD`, object ids or `refs/stash@{n}` forms built here, all valid revisions;
  // the builder re-validates every revision anyway.
  return s as Revspec;
}

const headRev = rev('HEAD');
const headCommit = rev('HEAD^{commit}');

function validateOptions(opts: DiffOptions): Result<never> | undefined {
  const bad = validCount('context', opts.context) ?? validCount('renameLimit', opts.renameLimit);
  if (bad !== undefined) return bad;
  if (opts.maxBytes !== undefined && (!Number.isSafeInteger(opts.maxBytes) || opts.maxBytes < 0)) {
    return engineErr(
      'InvalidArgument',
      'diff.maxBytes',
      'maxBytes must be a non-negative integer.',
    );
  }
  if (opts.algorithm !== undefined && !algorithms.has(opts.algorithm)) {
    return engineErr('InvalidArgument', 'diff.algorithm', 'Unknown diff algorithm.');
  }
  if (opts.ignoreWhitespace !== undefined && !(opts.ignoreWhitespace in whitespaceFlags)) {
    return engineErr('InvalidArgument', 'diff.whitespace', 'Unknown whitespace mode.');
  }
  return undefined;
}

/**
 * Options shared by summaries and patches (renames on by default, copies opt-in). Whitespace
 * and algorithm options shape hunks only, so summaries leave them out: with `-w` git still lists
 * a whitespace-only change in `--raw` but drops it from `--numstat`, which would unpair the two
 * sections.
 */
function withOptions(
  b: GitCommandBuilder,
  opts: DiffOptions,
  mode: 'summary' | 'patch',
): GitCommandBuilder {
  let x = b.flag('--no-color').flag('--no-ext-diff').flag('--no-textconv');
  x = opts.renames === false ? x.flag('--no-renames') : x.flag('--find-renames');
  if (opts.copies === true) x = x.flag('--find-copies');
  if (opts.renameLimit !== undefined) x = x.flag(`-l${String(opts.renameLimit)}`);
  if (mode === 'summary') return x;
  const ws = whitespaceFlags[opts.ignoreWhitespace ?? 'none'];
  if (ws !== undefined) x = x.flag(ws);
  if (opts.algorithm !== undefined) x = x.opt('--diff-algorithm', opts.algorithm);
  return x;
}

/** A file of the summary whose patch git left empty (e.g. only ignored whitespace changed). */
function withoutHunks(f: FileDiffSummary): FileDiff {
  return {
    ...f,
    hunks: [],
    eol: 'lf',
    truncated: false,
    noNewlineAtEof: { old: false, new: false },
  };
}

/** Diff of a commit against its first parent (the empty tree for a root commit). */
function firstParentForm(oid: Oid): DiffForm {
  return { sub: 'diff-tree', flags: ['-r'], revs: [rev(oid)] };
}

function notInDiff(path: string): Result<never> {
  return engineErr('NotFound', 'diff.path', 'The path {path} is not part of this diff.', { path });
}

function byPath(a: FileDiffSummary, b: FileDiffSummary): number {
  return a.path < b.path ? -1 : a.path > b.path ? 1 : 0;
}

/**
 * Diffs in two phases.
 *
 * Forms: `worktree` = `diff -2` (index → worktree; an unmerged path against "ours" instead of a
 * combined `--cc` patch), `index` = `diff --cached`, `head` = `diff HEAD` (the empty tree when
 * HEAD is unborn), `commit` = `diff-tree -r --root --diff-merges=first-parent <oid>` (first
 * parent), `diff-tree -r <parent> <oid>` (a given parent) or one diff per parent (`'all'`: the
 * files that differ from every parent, hunks against the first), `range` = `diff-tree -r <from>
 * <to>`, `stash` = `diff-tree -r stash@{n}^1 stash@{n}`, `commitVsWorktree` = `diff <oid>`.
 *
 * Every form passes `--no-color --no-ext-diff --no-textconv`, `--find-renames` (or
 * `--no-renames`), optional `--find-copies` and `-l<n>`. Patches add whitespace and algorithm
 * flags and `-p --src-prefix=a/ --dst-prefix=b/ --submodule=short [-U<n>]`, and are cut at
 * `DiffOptions.maxBytes` per file (`FileDiff.truncated`); summary counts include whitespace
 * changes. `file` reads the summary first (so a renamed file is diffed together with its old
 * path) and returns a file without hunks when git prints no patch for it (only ignored
 * whitespace changed); `patch` with paths and rename detection does the same expansion.
 * `combinedSummary(oids)` is the union of each commit's first-parent changes (first occurrence
 * wins), sorted by path.
 *
 * @returns Err with `Unsupported` for `worktree`, `index`, `head` and `commitVsWorktree` in a
 *   bare repository, `InvalidArgument` for a malformed spec or option.
 */
export class DiffCli implements DiffPort {
  readonly #ctx: ReadContext;
  readonly #log: Pick<CommitLogPort, 'commit'>;

  constructor(ctx: ReadContext, log: Pick<CommitLogPort, 'commit'>) {
    this.#ctx = ctx;
    this.#log = log;
  }

  async summary(
    repo: RepositoryInfo,
    spec: DiffSpec,
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<Diff> {
    const bad = abortedResult(o) ?? validateOptions(opts);
    if (bad !== undefined) return bad;
    const plan = await this.#plan(repo, spec, o);
    if (!plan.ok) return plan;
    const files = await this.#planSummary(repo, plan.value, opts, o);
    return files.ok ? ok({ files: files.value, truncated: false }) : files;
  }

  async file(
    repo: RepositoryInfo,
    spec: DiffSpec,
    path: RepoRelativePath,
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<FileDiff> {
    const bad = abortedResult(o) ?? validateOptions(opts);
    if (bad !== undefined) return bad;
    const plan = await this.#plan(repo, spec, o);
    if (!plan.ok) return plan;
    const summary = await this.#planSummary(repo, plan.value, opts, o);
    if (!summary.ok) return summary;
    const entry = summary.value.find((f) => f.path === path);
    if (entry === undefined) return notInDiff(path);
    const paths = entry.origPath === undefined ? [path] : [path, entry.origPath];
    const form = plan.value.kind === 'single' ? plan.value.form : plan.value.forms[0];
    let found: FileDiff | undefined;
    const stream = this.#patchStream(repo, form, paths, opts, o);
    for await (const f of stream) {
      if (f.path === path) {
        found = f;
        break;
      }
    }
    if (found !== undefined) return ok(found);
    const done = await stream.completion;
    if (!done.ok) return done;
    return ok(withoutHunks(entry));
  }

  patch(
    repo: RepositoryInfo,
    spec: DiffSpec,
    paths: readonly RepoRelativePath[],
    opts: DiffOptions,
    o?: CallOptions,
  ): ResultStream<FileDiff> {
    const bad = validateOptions(opts);
    if (bad !== undefined) return settledStream(bad);
    // Planning (and the rename expansion) runs git, so it happens on the first `next()`.
    return forwardStream(async (signal) => {
      const call: CallOptions = { ...o, signal };
      const plan = await this.#plan(repo, spec, call);
      if (!plan.ok) return plan;
      const scoped = await this.#patchPaths(repo, plan.value, paths, opts, call);
      if (!scoped.ok) return scoped;
      if (scoped.value === 'none') return ok(settledStream(ok({ count: 0, partial: false })));
      const form = plan.value.kind === 'single' ? plan.value.form : plan.value.forms[0];
      return ok(this.#patchStream(repo, form, scoped.value, opts, call));
    }, o);
  }

  async combinedSummary(
    repo: RepositoryInfo,
    oids: readonly Oid[],
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<Diff> {
    const bad = abortedResult(o) ?? validateOptions(opts);
    if (bad !== undefined) return bad;
    const valid: Oid[] = [];
    for (const oid of oids) {
      const v = typeof oid === 'string' ? parseOid(oid) : parseOid('');
      if (!v.ok) return v;
      valid.push(v.value);
    }
    const perCommit = await mapLimit(valid, diffConcurrency, (oid) =>
      this.#summaryOf(repo, firstParentForm(oid), opts, o),
    );
    if (!perCommit.ok) return perCommit;
    const seen = new Map<string, FileDiffSummary>();
    for (const files of perCommit.value) {
      for (const f of files) if (!seen.has(f.path)) seen.set(f.path, f);
    }
    return ok({ files: [...seen.values()].sort(byPath), truncated: false });
  }

  /** Resolves a spec into git invocations. */
  async #plan(
    repo: RepositoryInfo,
    spec: DiffSpec,
    o: CallOptions | undefined,
  ): AsyncResult<DiffPlan> {
    const single = (form: DiffForm): Result<DiffPlan> => ok({ kind: 'single', form });
    if (worktreeKinds.has(spec.kind) && (repo.isBare || repo.worktree === null)) {
      // Like StatusPort: a bare repository has no index or working tree to compare with.
      return engineErr('Unsupported', 'diff.bare', 'A bare repository has no working tree.');
    }
    switch (spec.kind) {
      case 'worktree':
        return single({ sub: 'diff', flags: ['-2'], revs: [] });
      case 'index':
        return single({ sub: 'diff', flags: ['--cached'], revs: [] });
      case 'head': {
        const born = await this.#headBorn(repo, o);
        if (!born.ok) return born;
        return single({
          sub: 'diff',
          flags: [],
          revs: [born.value ? headRev : rev(emptyTreeOids[repo.objectFormat])],
        });
      }
      case 'commitVsWorktree': {
        const oid = parseOid(spec.oid);
        if (!oid.ok) return oid;
        return single({ sub: 'diff', flags: [], revs: [rev(oid.value)] });
      }
      case 'range':
        return single({ sub: 'diff-tree', flags: ['-r'], revs: [spec.from, spec.to] });
      case 'stash': {
        if (!Number.isSafeInteger(spec.index) || spec.index < 0) {
          return engineErr('InvalidArgument', 'diff.stash', 'A stash index must be 0 or more.');
        }
        const entry = `refs/stash@{${String(spec.index)}}`;
        return single({ sub: 'diff-tree', flags: ['-r'], revs: [rev(`${entry}^1`), rev(entry)] });
      }
      case 'commit':
        return this.#commitPlan(repo, spec.oid, spec.parent ?? 'first', o);
      default:
        return assertNever(spec);
    }
  }

  async #commitPlan(
    repo: RepositoryInfo,
    commitOid: string,
    parent: string,
    o: CallOptions | undefined,
  ): AsyncResult<DiffPlan> {
    const oid = parseOid(commitOid);
    if (!oid.ok) return oid;
    if (parent === 'first') return ok({ kind: 'single', form: firstParentForm(oid.value) });
    if (parent !== 'all') {
      const p = parseOid(parent);
      if (!p.ok) return p;
      return ok({
        kind: 'single',
        form: { sub: 'diff-tree', flags: ['-r'], revs: [rev(p.value), rev(oid.value)] },
      });
    }
    const commit = await this.#log.commit(repo, oid.value, o);
    if (!commit.ok) {
      return commit.error.code === 'NotFound'
        ? engineErr('UnknownRevision', 'diff.commit', 'Unknown commit {oid}.', { oid: commitOid })
        : commit;
    }
    const [first, ...others] = commit.value.parents;
    if (first === undefined || others.length === 0) {
      return ok({ kind: 'single', form: firstParentForm(oid.value) });
    }
    const form = (p: Oid): DiffForm => ({
      sub: 'diff-tree',
      flags: ['-r'],
      revs: [rev(p), rev(oid.value)],
    });
    return ok({ kind: 'combined', forms: [form(first), ...others.map(form)] });
  }

  async #headBorn(repo: RepositoryInfo, o: CallOptions | undefined): AsyncResult<boolean> {
    const b = readCommand(this.#ctx, repo)
      .sub('rev-parse')
      .flag('--verify')
      .flag('-q')
      .rev(headCommit)
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, b, o);
    return run.ok ? ok(run.value.exitCode === 0) : run;
  }

  async #planSummary(
    repo: RepositoryInfo,
    plan: DiffPlan,
    opts: DiffOptions,
    o: CallOptions | undefined,
  ): AsyncResult<readonly FileDiffSummary[]> {
    if (plan.kind === 'single') return this.#summaryOf(repo, plan.form, opts, o);
    const perParent = await mapLimit(plan.forms, diffConcurrency, (form) =>
      this.#summaryOf(repo, form, opts, o),
    );
    if (!perParent.ok) return perParent;
    const [first = [], ...rest] = perParent.value;
    const others = rest.map((files) => new Set(files.map((f) => f.path)));
    return ok(first.filter((f) => others.every((s) => s.has(f.path))));
  }

  /** `--raw -z --numstat` of one form. */
  async #summaryOf(
    repo: RepositoryInfo,
    form: DiffForm,
    opts: DiffOptions,
    o: CallOptions | undefined,
  ): AsyncResult<readonly FileDiffSummary[]> {
    const run = await runGit(this.#ctx, this.#command(repo, form, opts, 'summary', []), o);
    if (!run.ok) return run;
    return new DiffRawParser().parseAll(run.value.stdout);
  }

  /**
   * The pathspecs of a patch of `paths` (all files when empty). With rename or copy detection
   * the old path of a renamed or copied file is added so git can pair them; a combined plan is
   * restricted to the files that differ from every parent. `'none'` when nothing remains.
   */
  async #patchPaths(
    repo: RepositoryInfo,
    plan: DiffPlan,
    paths: readonly RepoRelativePath[],
    opts: DiffOptions,
    o: CallOptions | undefined,
  ): AsyncResult<readonly RepoRelativePath[] | 'none'> {
    const detects = opts.renames !== false || opts.copies === true;
    if (plan.kind === 'single' && (paths.length === 0 || !detects)) return ok(paths);
    const summary = await this.#planSummary(repo, plan, opts, o);
    if (!summary.ok) return summary;
    const wanted = paths.length === 0 ? undefined : new Set<string>(paths);
    const out = new Set<RepoRelativePath>();
    for (const f of summary.value) {
      if (wanted !== undefined && !wanted.has(f.path)) continue;
      out.add(f.path);
      if (f.origPath !== undefined) out.add(f.origPath);
    }
    return ok(out.size === 0 ? 'none' : [...out]);
  }

  /** Streams the unified patches of one form, limited to `paths` (all files when empty). */
  #patchStream(
    repo: RepositoryInfo,
    form: DiffForm,
    paths: readonly RepoRelativePath[],
    opts: DiffOptions,
    o: CallOptions | undefined,
  ): ResultStream<FileDiff> {
    const command = this.#command(repo, form, opts, 'patch', paths);
    return streamParsed(
      this.#ctx,
      () => command.tryBuild(),
      new UnifiedDiffParser(opts.maxBytes === undefined ? {} : { maxBytesPerFile: opts.maxBytes }),
      { map: (d: FileDiff) => d },
      o,
    );
  }

  /** The git command of one form, as a summary or as a patch limited to `paths`. */
  #command(
    repo: RepositoryInfo,
    form: DiffForm,
    opts: DiffOptions,
    mode: 'summary' | 'patch',
    paths: readonly RepoRelativePath[],
  ): GitCommandBuilder {
    let b = readCommand(this.#ctx, repo).sub(form.sub);
    for (const f of form.flags) b = b.flag(f);
    if (form.sub === 'diff-tree') {
      b = b.flag('--no-commit-id');
      if (form.revs.length === 1) b = b.flag('--root').flag('--diff-merges=first-parent');
    }
    b = withOptions(b, opts, mode);
    if (mode === 'summary') {
      b = b.flag('--raw').flag('-z').flag('--numstat');
    } else {
      b = b.flag('-p').flag('--src-prefix=a/').flag('--dst-prefix=b/').flag('--submodule=short');
      if (opts.context !== undefined) b = b.flag(`-U${String(opts.context)}`);
    }
    for (const r of form.revs) b = b.rev(r);
    return b.pathspecs(paths.map((p) => ({ path: p })));
  }
}
