/**
 * `StashCli`: stash push/apply/pop/drop, single-path apply, order-preserving rename and the
 * `create`/`store` plumbing (F-058, F-059, F-060).
 */
import {
  parseRepoRelativePath,
  parseRevspec,
  type Oid,
  type RepositoryInfo,
  type StashRef,
} from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { Pathspec, StashApplyOptions, StashPort, StashPushOptions } from '@git-averse/ports';

import {
  aborted,
  checkStashIndex,
  engineError,
  headRev,
  invalidArgument,
  oidFromOutput,
  oidRev,
  stashSelector,
  text,
  withoutSignal,
  type Refinement,
  type WriteContext,
} from './internal/context.js';
import type { RefUpdateCli } from './ref-update.js';

const stashRules: readonly Refinement[] = [
  {
    id: 'stashMissing',
    pattern: /is not a valid reference|^fatal: log for 'stash' only has \d+ entries/m,
    code: 'NotFound',
    fallback: 'The stash entry does not exist.',
    from: ['UnknownRevision', 'GitFailed'],
  },
  {
    id: 'stashIndexConflicts',
    pattern: /^Conflicts in index\. Try without --index\./m,
    code: 'Conflict',
    fallback: 'The stashed index does not apply cleanly.',
  },
  {
    id: 'stashUnborn',
    pattern: /You do not have the initial commit yet/,
    code: 'PreconditionFailed',
    reason: 'unbornBranch',
    fallback: 'The current branch has no commits yet.',
  },
];

/** Every path of the repository, as a magic pathspec (see {@link StashCli.push}). */
const wholeTree: readonly Pathspec[] = [{ path: '*', magic: 'top' }];

/** One-line stash message (reflog subjects cannot hold line breaks). */
function oneLine(message: string): string {
  return message.replace(/[\r\n]+/g, ' ').trim();
}

/** One record of `git diff-index --raw -z --no-renames`. */
interface RawChange {
  readonly newMode: string;
  readonly newOid: string;
  readonly path: string;
}

/** Parses `:<old mode> <new mode> <old oid> <new oid> <status>\0<path>\0` records. */
export function parseRawChanges(bytes: Uint8Array): Result<readonly RawChange[]> {
  const tokens = text(bytes).split('\0');
  if (tokens[tokens.length - 1] === '') tokens.pop();
  const out: RawChange[] = [];
  for (let i = 0; i < tokens.length; i += 2) {
    const header = tokens[i] ?? '';
    const path = tokens[i + 1];
    const fields = header.startsWith(':') ? header.slice(1).split(' ') : [];
    const [, newMode, , newOid] = fields;
    if (
      fields.length !== 5 ||
      newMode === undefined ||
      newOid === undefined ||
      path === undefined
    ) {
      return err(
        AppError.create({
          code: 'ParseError',
          message: { key: 'error.write.diffIndex', fallback: 'Unexpected git diff-index output.' },
          details: { near: header.slice(0, 120) },
        }),
      );
    }
    out.push({ newMode, newOid, path });
  }
  return ok(out);
}

/** True when `listed` (a path from ls-tree) is selected by the literal pathspec `spec`. */
function covers(spec: Pathspec, listed: string): boolean {
  const p = parseRepoRelativePath(spec.path);
  if (!p.ok) return false;
  return listed === p.value || listed.startsWith(`${p.value}/`);
}

/** Git CLI implementation of {@link StashPort}. */
export class StashCli implements StashPort {
  readonly #ctx: WriteContext;
  readonly #plumbing: RefUpdateCli;
  #tmpCounter = 0;

  constructor(ctx: WriteContext, plumbing: RefUpdateCli) {
    this.#ctx = ctx;
    this.#plumbing = plumbing;
  }

  /** `refs/stash`, or null when there is no stash. */
  async #stashTip(repo: RepositoryInfo, o?: CallOptions): AsyncResult<string | null> {
    const r = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('rev-parse')
        .flag('-q')
        .flag('--verify')
        .arg('refs/stash')
        .expectExit(0, 1),
      o,
    );
    if (!r.ok) return r;
    return ok(r.value.exitCode === 0 ? text(r.value.stdout).trim() : null);
  }

  async #entry(repo: RepositoryInfo, index: number, o?: CallOptions): AsyncResult<StashRef> {
    const list = await this.#ctx.stashList(repo, o);
    if (!list.ok) return list;
    const entry = list.value[index];
    if (entry !== undefined) return ok(entry);
    return err(
      engineError(
        'NotFound',
        'stashMissing',
        'The stash entry {index} does not exist.',
        undefined,
        {
          index,
        },
      ),
    );
  }

  /**
   * `git stash push [-m <msg>] [--include-untracked] [--keep-index] [--staged] [-- paths]`.
   *
   * @returns the new `stash@{0}`, or null when git found nothing to stash; Err with
   *   `InvalidArgument` for `staged` together with `includeUntracked` (git refuses the pair).
   */
  async push(
    repo: RepositoryInfo,
    opts: StashPushOptions,
    o?: CallOptions,
  ): AsyncResult<StashRef | null> {
    if (opts.staged === true && opts.includeUntracked === true) {
      return err(
        invalidArgument('stashStagedUntracked', 'Staged-only and untracked cannot be combined.'),
      );
    }
    const message = opts.message === undefined ? '' : oneLine(opts.message);
    if (message.includes('\0')) {
      return err(invalidArgument('stashMessageNul', 'A stash message must not contain NUL.'));
    }
    const before = await this.#stashTip(repo, o);
    if (!before.ok) return before;
    // No -q: it also silences git's error messages (e.g. a held index.lock).
    let b = this.#ctx.git(repo).sub('stash push');
    if (message !== '') b = b.opt('-m', message);
    if (opts.includeUntracked === true) b = b.flag('--include-untracked');
    if (opts.keepIndex === true) b = b.flag('--keep-index');
    if (opts.staged === true) b = b.flag('--staged');
    if (opts.paths !== undefined && opts.paths.length > 0) {
      b = b.pathspecs(opts.paths);
    } else if (opts.includeUntracked === true || opts.keepIndex === true) {
      // Without paths, these two hand `:/` to helper commands (`clean`, `checkout`), which the
      // builder's `--literal-pathspecs` turns into a literal, non-matching path: `--keep-index`
      // fails and `--include-untracked` leaves the stashed files behind. `:(top)*` selects the
      // same changes and keeps pathspec magic on. The plain and `--staged` forms run no helper
      // with a pathspec, so they keep git's native (`reset --hard`) path.
      b = b.pathspecs(wholeTree);
    }
    const r = await this.#ctx.explainSilentLock(repo, await this.#ctx.exec(b, o, stashRules), o);
    if (!r.ok) return r;
    const after = await this.#stashTip(repo, o);
    if (!after.ok) return after;
    if (after.value === null || after.value === before.value) return ok(null);
    return this.#entry(repo, 0, o);
  }

  async #applyOrPop(
    action: 'stash apply' | 'stash pop',
    repo: RepositoryInfo,
    index: number,
    opts: StashApplyOptions,
    o?: CallOptions,
  ): AsyncResult<void> {
    const i = checkStashIndex(index);
    if (!i.ok) return i;
    let b = this.#ctx.git(repo).sub(action).flag('-q');
    if (opts.reinstateIndex === true) b = b.flag('--index');
    const r = await this.#ctx.exec(b.rev(stashSelector(i.value)), o, stashRules);
    return this.#ctx.explainSilentLock(repo, r, o);
  }

  /** `git stash apply [--index] stash@{n}`. */
  apply(
    repo: RepositoryInfo,
    index: number,
    opts: StashApplyOptions,
    o?: CallOptions,
  ): AsyncResult<void> {
    return this.#applyOrPop('stash apply', repo, index, opts, o);
  }

  /** `git stash pop [--index] stash@{n}` (git keeps the entry when the apply conflicts). */
  pop(
    repo: RepositoryInfo,
    index: number,
    opts: StashApplyOptions,
    o?: CallOptions,
  ): AsyncResult<void> {
    return this.#applyOrPop('stash pop', repo, index, opts, o);
  }

  /** `git stash drop stash@{n}`. */
  async drop(repo: RepositoryInfo, index: number, o?: CallOptions): AsyncResult<void> {
    const i = checkStashIndex(index);
    if (!i.ok) return i;
    return this.#ctx.exec(
      this.#ctx.git(repo).sub('stash drop').flag('-q').rev(stashSelector(i.value)),
      o,
      stashRules,
    );
  }

  /**
   * `git checkout <stash> -- paths` (paths only in the untracked-files commit come from
   * `<stash>^3`), then `git restore --staged -- paths` unless `staged`.
   */
  async applyPaths(
    repo: RepositoryInfo,
    index: number,
    paths: readonly Pathspec[],
    opts: { readonly staged?: boolean },
    o?: CallOptions,
  ): AsyncResult<void> {
    const i = checkStashIndex(index);
    if (!i.ok) return i;
    if (paths.length === 0) return ok(undefined);
    const entry = await this.#entry(repo, i.value, o);
    if (!entry.ok) return entry;
    const groups = await this.#partition(repo, entry.value, paths, o);
    if (!groups.ok) return groups;
    for (const [source, specs] of groups.value) {
      const r = await this.#ctx.exec(
        this.#ctx.git(repo).sub('checkout').rev(oidRev(source)).pathspecs(specs),
        o,
        stashRules,
      );
      if (!r.ok) return r;
    }
    if (opts.staged === true) return ok(undefined);
    return this.#ctx.exec(this.#ctx.git(repo).sub('restore').flag('--staged').pathspecs(paths), o);
  }

  /**
   * Groups pathspecs by the stash commit that holds them: the stash commit itself, or its
   * untracked-files parent. Magic pathspecs and stashes without untracked files are not split.
   */
  async #partition(
    repo: RepositoryInfo,
    entry: StashRef,
    paths: readonly Pathspec[],
    o?: CallOptions,
  ): AsyncResult<readonly (readonly [Oid, readonly Pathspec[]])[]> {
    const literal = paths.every((p) => p.magic === undefined || p.magic === 'literal');
    if (entry.untrackedOid === undefined || !literal) return ok([[entry.oid, paths]]);
    const inTracked = await this.#lsTree(repo, entry.oid, paths, o);
    if (!inTracked.ok) return inTracked;
    const tracked = paths.filter((p) => inTracked.value.some((l) => covers(p, l)));
    const rest = paths.filter((p) => !tracked.includes(p));
    const groups: (readonly [Oid, readonly Pathspec[]])[] = [];
    if (tracked.length > 0) groups.push([entry.oid, tracked]);
    if (rest.length > 0) groups.push([entry.untrackedOid, rest]);
    return ok(groups);
  }

  async #lsTree(
    repo: RepositoryInfo,
    tree: Oid,
    paths: readonly Pathspec[],
    o?: CallOptions,
  ): AsyncResult<readonly string[]> {
    const r = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('ls-tree')
        .flag('-r')
        .flag('-z')
        .flag('--name-only')
        .flag('--full-tree')
        .rev(oidRev(tree))
        .pathspecs(paths),
      o,
    );
    if (!r.ok) return r;
    return ok(
      text(r.value.stdout)
        .split('\0')
        .filter((s) => s !== ''),
    );
  }

  /**
   * Changes the message of `stash@{index}` keeping every position (Template method): the
   * entries above and including `index` are dropped and stored back, oldest first, with the new
   * message for `index`. Stash commits are unchanged, so their times stay. If a store fails,
   * the remaining entries are stored back with their old messages before returning the error.
   */
  async rename(
    repo: RepositoryInfo,
    index: number,
    message: string,
    o?: CallOptions,
  ): AsyncResult<StashRef> {
    const i = checkStashIndex(index);
    if (!i.ok) return i;
    const text1 = oneLine(message);
    if (text1 === '' || text1.includes('\0')) {
      return err(invalidArgument('stashMessage', 'A stash message must be a non-empty line.'));
    }
    const list = await this.#ctx.stashList(repo, o);
    if (!list.ok) return list;
    const top = list.value.slice(0, i.value + 1);
    if (top.length !== i.value + 1) {
      return err(
        engineError(
          'NotFound',
          'stashMissing',
          'The stash entry {index} does not exist.',
          undefined,
          {
            index: i.value,
          },
        ),
      );
    }
    const rewritten = top.map((e, k) => ({
      oid: e.oid,
      message: k === i.value ? text1 : e.message,
    }));
    const r = await this.#reorder(repo, top, rewritten, o);
    if (!r.ok) return r;
    // The rewrite happened: report it even if the caller gave up meanwhile.
    return this.#entry(repo, i.value, withoutSignal(o));
  }

  /**
   * The template of every stash rewrite: drop `top.length` entries from the top, then store
   * `replacement` back from the last to the first so that `replacement[0]` ends as `stash@{0}`.
   * Cancellation is honoured only before the first drop: once started, the rewrite completes.
   */
  async #reorder(
    repo: RepositoryInfo,
    top: readonly StashRef[],
    replacement: readonly { readonly oid: Oid; readonly message: string }[],
    o?: CallOptions,
  ): AsyncResult<void> {
    const stop = aborted(o);
    if (stop !== undefined) return stop;
    // From here on the stash is half rewritten; a cancelled signal must not leave it so.
    const uninterrupted = withoutSignal(o);
    for (let k = 0; k < top.length; k++) {
      const d = await this.drop(repo, 0, uninterrupted);
      if (!d.ok) {
        await this.#restore(repo, top.slice(0, k), uninterrupted);
        return d;
      }
    }
    for (let k = replacement.length - 1; k >= 0; k--) {
      const e = replacement[k];
      if (e === undefined) continue;
      const s = await this.store(repo, e.oid, e.message, uninterrupted);
      if (!s.ok) {
        await this.#restore(repo, top.slice(0, k + 1), uninterrupted);
        return s;
      }
    }
    return ok(undefined);
  }

  /** Best effort: stores `entries` back (last first) with their original messages. */
  async #restore(
    repo: RepositoryInfo,
    entries: readonly StashRef[],
    o?: CallOptions,
  ): Promise<void> {
    for (let k = entries.length - 1; k >= 0; k--) {
      const e = entries[k];
      if (e === undefined) continue;
      const s = await this.store(repo, e.oid, e.message, o);
      if (!s.ok) {
        this.#ctx.logger.error('stash.reorder.restoreFailed', { oid: e.oid, code: s.error.code });
      }
    }
  }

  /**
   * `git stash create` for all changes; for `paths`, the same commits built with a temporary
   * index: HEAD plus the staged changes of `paths` (index commit), plus their tracked worktree
   * changes (worktree commit), parented like git's stash commits.
   */
  async create(
    repo: RepositoryInfo,
    paths?: readonly Pathspec[],
    o?: CallOptions,
  ): AsyncResult<Oid | null> {
    if (paths === undefined) {
      const r = await this.#ctx.run(this.#ctx.git(repo).sub('stash create'), o, stashRules);
      if (!r.ok) return r;
      if (text(r.value.stdout).trim() === '') return ok(null);
      return oidFromOutput(r.value, 'stash create');
    }
    if (paths.length === 0) return ok(null);
    const head = await this.#ctx.headOid(repo, o);
    if (!head.ok) return head;
    if (head.value === null) {
      return err(
        engineError('PreconditionFailed', 'stashUnborn', 'The current branch has no commits yet.', {
          reason: 'unbornBranch',
        }),
      );
    }
    const tmp = this.#ctx.path.join(
      repo.gitDir,
      `git-averse-stash-${String(this.#ctx.deps.clock.now())}-${String(this.#tmpCounter++)}.index`,
    );
    try {
      return await this.#createWithIndex(repo, head.value, paths, tmp, o);
    } finally {
      const removed = await this.#ctx.fs.remove(tmp, { recursive: false });
      if (!removed.ok) this.#ctx.logger.warn('stash.create.tmpIndexLeft', { path: tmp });
    }
  }

  async #createWithIndex(
    repo: RepositoryInfo,
    head: Oid,
    paths: readonly Pathspec[],
    tmp: string,
    o?: CallOptions,
  ): AsyncResult<Oid | null> {
    const env = { GIT_INDEX_FILE: tmp };
    const read = await this.#plumbing.readTree(repo, head, { indexFile: tmp }, o);
    if (!read.ok) return read;
    const staged = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('diff-index')
        .flag('--cached')
        .flag('--raw')
        .flag('-z')
        .flag('--no-renames')
        .rev(oidRev(head))
        .pathspecs(paths),
      o,
    );
    if (!staged.ok) return staged;
    const changes = parseRawChanges(staged.value.stdout);
    if (!changes.ok) return changes;
    if (changes.value.length > 0) {
      // --index-info: `<mode> <oid>\t<path>`; mode 0 removes the path.
      const info = changes.value.map((c) => `${c.newMode} ${c.newOid}\t${c.path}\0`).join('');
      const upd = await this.#ctx.exec(
        this.#ctx
          .git(repo)
          .sub('update-index')
          .flag('-z')
          .flag('--index-info')
          .env(env)
          .stdin(info),
        o,
      );
      if (!upd.ok) return upd;
    }
    const indexTree = await this.#plumbing.writeTree(repo, { indexFile: tmp }, o);
    if (!indexTree.ok) return indexTree;
    const add = await this.#ctx.exec(
      this.#ctx.git(repo).sub('add').flag('-u').env(env).pathspecs(paths),
      o,
    );
    if (!add.ok) return add;
    const worktreeTree = await this.#plumbing.writeTree(repo, { indexFile: tmp }, o);
    if (!worktreeTree.ok) return worktreeTree;
    const treeRev = parseRevspec(`${head}^{tree}`);
    if (!treeRev.ok) return treeRev;
    const headTree = await this.#ctx.run(
      this.#ctx.git(repo).sub('rev-parse').flag('--verify').rev(treeRev.value),
      o,
    );
    if (!headTree.ok) return headTree;
    const base = oidFromOutput(headTree.value, 'rev-parse');
    if (!base.ok) return base;
    if (indexTree.value === base.value && worktreeTree.value === base.value) return ok(null);
    const label = await this.#label(repo, o);
    if (!label.ok) return label;
    const indexCommit = await this.#plumbing.commitTree(
      repo,
      indexTree.value,
      [head],
      `index on ${label.value}\n`,
      o,
    );
    if (!indexCommit.ok) return indexCommit;
    return this.#plumbing.commitTree(
      repo,
      worktreeTree.value,
      [head, indexCommit.value],
      `WIP on ${label.value}\n`,
      o,
    );
  }

  /** `<branch>: <short oid> <subject>` as git's own stash messages. */
  async #label(repo: RepositoryInfo, o?: CallOptions): AsyncResult<string> {
    const branch = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('symbolic-ref')
        .flag('-q')
        .flag('--short')
        .arg('HEAD')
        .expectExit(0, 1),
      o,
    );
    if (!branch.ok) return branch;
    const subject = await this.#ctx.run(
      this.#ctx.git(repo).sub('log').flag('-1').opt('--format', '%h %s').rev(headRev),
      o,
    );
    if (!subject.ok) return subject;
    const b = branch.value.exitCode === 0 ? text(branch.value.stdout).trim() : '(no branch)';
    return ok(`${b}: ${text(subject.value.stdout).trim()}`);
  }

  /** `git stash store -m <message> <oid>`: the commit becomes `stash@{0}`. */
  async store(repo: RepositoryInfo, oid: Oid, message: string, o?: CallOptions): AsyncResult<void> {
    const line = oneLine(message);
    if (line.includes('\0')) {
      return err(invalidArgument('stashMessageNul', 'A stash message must not contain NUL.'));
    }
    let b = this.#ctx.git(repo).sub('stash store').flag('-q');
    if (line !== '') b = b.opt('-m', line);
    return this.#ctx.exec(b.rev(oidRev(oid)), o, stashRules);
  }
}
