/**
 * `ConflictCli`: unmerged paths (`ls-files -u -z`), their stage contents through the
 * `cat-file --batch-command` pool, quick resolve to one side and marking paths resolved
 * (F-090, F-091, F-092 backend).
 */
import {
  parseRepoRelativePath,
  type RepoRelativePath,
  type RepositoryInfo,
} from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import { engineError, invalidArgument, type RewriteContext } from './internal/context.js';
import type {
  ConflictEntry,
  ConflictPort,
  ConflictSide,
  ConflictStages,
  StageContent,
  StageInfo,
  StageReadOptions,
} from './types.js';

/** Above this many paths, conflicts are listed whole and filtered (argv length). */
const entriesPathspecLimit = 64;

/** Default byte cap of one stage read by {@link ConflictCli.stages}. */
export const defaultStageMaxBytes = 16 * 1024 * 1024;

/** Validates a non-empty list of repository-relative paths (deduplicated, order kept). */
export function checkPaths(
  paths: readonly RepoRelativePath[],
): Result<readonly RepoRelativePath[]> {
  const list: unknown = paths;
  if (!Array.isArray(list) || paths.length === 0) {
    return err(invalidArgument('pathsEmpty', 'Choose at least one path.'));
  }
  const seen = new Set<string>();
  const out: RepoRelativePath[] = [];
  for (const p of paths) {
    const raw: unknown = p;
    const parsed = typeof raw === 'string' ? parseRepoRelativePath(raw) : parseRepoRelativePath('');
    if (!parsed.ok || parsed.value !== raw) {
      return err(invalidArgument('path', 'A path is not a valid repository-relative path.'));
    }
    if (!seen.has(parsed.value)) {
      seen.add(parsed.value);
      out.push(parsed.value);
    }
  }
  return ok(out);
}

function notConflicted(path: string): Result<never> {
  return err(
    engineError(
      'NotFound',
      'notConflicted',
      'The path {path} has no conflict.',
      { reason: 'notConflicted' },
      { path },
    ),
  );
}

/** The `--index-info -z` record that sets stage 0 of `path`, or removes the path (`null`). */
export function indexInfoRecords(
  path: string,
  stage: StageInfo | undefined,
  nullOid: string,
): string {
  // Mode 0 removes every stage of the path; a stage-0 entry then resolves it.
  const remove = `0 ${nullOid}\t${path}\0`;
  return stage === undefined ? remove : `${remove}${stage.mode} ${stage.oid} 0\t${path}\0`;
}

/** Git CLI implementation of {@link ConflictPort}. */
export class ConflictCli implements ConflictPort {
  readonly #ctx: RewriteContext;

  constructor(ctx: RewriteContext) {
    this.#ctx = ctx;
  }

  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly ConflictEntry[]> {
    return this.#ctx.conflicts(repo, undefined, o);
  }

  /** The conflict entries of exactly `paths`; `NotFound` for the first one without conflict. */
  async #entries(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    o?: CallOptions,
  ): AsyncResult<readonly ConflictEntry[]> {
    // `ls-files` cannot read pathspecs from stdin: long lists filter the full listing instead.
    const listed = await this.#ctx.conflicts(
      repo,
      paths.length > entriesPathspecLimit ? undefined : paths,
      o,
    );
    if (!listed.ok) return listed;
    const byPath = new Map<string, ConflictEntry>(listed.value.map((e) => [e.path, e]));
    const out: ConflictEntry[] = [];
    for (const p of paths) {
      const e = byPath.get(p);
      if (e === undefined) return notConflicted(p);
      out.push(e);
    }
    return ok(out);
  }

  async stages(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    o?: StageReadOptions,
  ): AsyncResult<ConflictStages> {
    const checked = checkPaths([path]);
    if (!checked.ok) return checked;
    const maxBytes = o?.maxBytes ?? defaultStageMaxBytes;
    if (!Number.isSafeInteger(maxBytes) || maxBytes < 0) {
      return err(invalidArgument('maxBytes', 'The byte cap must be a non-negative integer.'));
    }
    const entries = await this.#entries(repo, [path], o);
    if (!entries.ok) return entries;
    const entry = entries.value[0];
    if (entry === undefined) return notConflicted(path);
    const read = async (stage: StageInfo | undefined): AsyncResult<StageContent | undefined> => {
      if (stage === undefined) return ok(undefined);
      if (stage.mode === '160000') {
        // A gitlink names a commit of the submodule, not an object of this repository.
        return ok({ ...stage, size: 0, bytes: new Uint8Array(), truncated: false });
      }
      const r = await this.#ctx.pool(repo).read(stage.oid, {
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        maxBytes,
      });
      if (!r.ok) return r;
      const body = r.value.body;
      const cut = body.length > maxBytes;
      return ok({
        ...stage,
        size: r.value.size,
        bytes: cut ? body.slice(0, maxBytes) : body,
        truncated: cut || r.value.truncated,
      });
    };
    const base = await read(entry.base);
    if (!base.ok) return base;
    const ours = await read(entry.ours);
    if (!ours.ok) return ours;
    const theirs = await read(entry.theirs);
    if (!theirs.ok) return theirs;
    return ok({
      path: entry.path,
      kind: entry.kind,
      type: entry.type,
      ...(base.value === undefined ? {} : { base: base.value }),
      ...(ours.value === undefined ? {} : { ours: ours.value }),
      ...(theirs.value === undefined ? {} : { theirs: theirs.value }),
    });
  }

  /**
   * 1. `git update-index -z --index-info` (stdin): every path loses its stages and gets the
   *    chosen side as stage 0, or stays removed when that side deleted it;
   * 2. `git checkout -- <paths>` rewrites the worktree files of the kept sides (submodules
   *    excepted); files of deleted sides are removed from the worktree.
   */
  async takeSide(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    side: ConflictSide,
    o?: CallOptions,
  ): AsyncResult<void> {
    const sideName: string = side;
    if (sideName !== 'ours' && sideName !== 'theirs') {
      return err(invalidArgument('side', 'Choose ours or theirs.'));
    }
    const checked = checkPaths(paths);
    if (!checked.ok) return checked;
    const worktree = repo.worktree;
    if (worktree === null) {
      return err(engineError('PreconditionFailed', 'bare', 'A bare repository has no worktree.'));
    }
    const entries = await this.#entries(repo, checked.value, o);
    if (!entries.ok) return entries;
    const nullOid = '0'.repeat(repo.objectFormat === 'sha256' ? 64 : 40);
    let records = '';
    const checkout: RepoRelativePath[] = [];
    const removed: RepoRelativePath[] = [];
    for (const e of entries.value) {
      const stage = e[side];
      records += indexInfoRecords(e.path, stage, nullOid);
      if (stage === undefined) removed.push(e.path);
      else if (stage.mode !== '160000') checkout.push(e.path);
    }
    const update = await this.#ctx.run(
      this.#ctx.git(repo).sub('update-index').flag('-z').flag('--index-info').stdin(records),
      o,
    );
    if (!update.ok) return update;
    if (checkout.length > 0) {
      const co = await this.#ctx.run(
        this.#ctx
          .git(repo)
          .sub('checkout')
          .pathspecs(checkout.map((path) => ({ path }))),
      );
      if (!co.ok) return co;
    }
    if (removed.length === 0) return ok(undefined);
    const root = await this.#ctx.fs.realpath(worktree);
    if (!root.ok) return root;
    for (const p of removed) {
      const native = this.#ctx.path.join(worktree, ...p.split('/'));
      if (!(await this.#insideWorktree(root.value, native))) continue;
      const st = await this.#ctx.fs.stat(native);
      if (st.ok && st.value?.kind === 'directory') continue;
      const rm = await this.#ctx.fs.remove(native, { recursive: false });
      if (!rm.ok) return rm;
    }
    return ok(undefined);
  }

  /**
   * True when the parent directory of `native` resolves inside the worktree: a leading
   * symbolic link (e.g. a directory replaced by a link to elsewhere) must never make a deletion
   * reach outside the repository. A missing parent means there is nothing to remove.
   */
  async #insideWorktree(root: string, native: string): Promise<boolean> {
    const parent = await this.#ctx.fs.realpath(this.#ctx.path.dirname(native));
    if (!parent.ok) return false;
    const rel = this.#ctx.path.relative(root, parent.value);
    const inside = rel === '' || (!rel.startsWith('..') && !this.#ctx.path.isAbsolute(rel));
    if (!inside) this.#ctx.logger.warn('rewrite.takeSide.outsideWorktree', {});
    return inside;
  }

  /** `git add -A -- <paths>` (stages content, modes and deletions; resolves the paths). */
  async markResolved(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    o?: CallOptions,
  ): AsyncResult<void> {
    const checked = checkPaths(paths);
    if (!checked.ok) return checked;
    if (repo.worktree === null) {
      return err(engineError('PreconditionFailed', 'bare', 'A bare repository has no worktree.'));
    }
    const r = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('add')
        .flag('-A')
        .pathspecs(checked.value.map((path) => ({ path }))),
      o,
    );
    return r.ok ? ok(undefined) : r;
  }
}
