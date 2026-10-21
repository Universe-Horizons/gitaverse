/**
 * `RefUpdateCli`: compare-and-swap ref updates with reflog, symbolic refs and the object
 * plumbing used for undo snapshots and the temporary-index backup (F-064).
 */
import {
  nullOid,
  parseRefName,
  parseRevspec,
  type Oid,
  type RefName,
  type RepositoryInfo,
  type Revspec,
  type TreeEntry,
} from '@git-averse/domain';
import type { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { RefUpdatePort, UpdatableRef } from '@git-averse/ports';

import {
  invalidArgument,
  oidFromOutput,
  oidRev,
  type Refinement,
  type WriteContext,
} from './internal/context.js';

const casRules: readonly Refinement[] = [
  {
    id: 'casMissing',
    pattern: /cannot lock ref '[^']*': unable to resolve reference/,
    code: 'PreconditionFailed',
    reason: 'refChanged',
    fallback: 'A reference changed since it was read.',
  },
];

const treeModes: Readonly<Record<TreeEntry['type'], ReadonlySet<string>>> = {
  blob: new Set(['100644', '100755', '120000']),
  tree: new Set(['040000', '40000']),
  commit: new Set(['160000']),
};

/** Reflog messages are one line: git would fold the rest anyway. */
function oneLine(reason: string): string {
  return reason.replace(/[\r\n]+/g, ' ').trim();
}

/** `HEAD` or a validated full ref name. */
function checkRef(ref: UpdatableRef): Result<string> {
  if (ref === 'HEAD') return ok(ref);
  const parsed = parseRefName(ref);
  return parsed.ok ? ok(parsed.value) : parsed;
}

/** A native absolute path for `GIT_INDEX_FILE` (git would resolve a relative one per cwd). */
function checkIndexFile(
  ctx: WriteContext,
  indexFile: string | undefined,
): Result<string | undefined> {
  if (indexFile === undefined) return ok(undefined);
  if (
    typeof indexFile !== 'string' ||
    indexFile.includes('\0') ||
    !ctx.path.isAbsolute(indexFile)
  ) {
    return err(invalidArgument('indexFile', 'An index file must be an absolute path.'));
  }
  return ok(indexFile);
}

/** Git CLI implementation of {@link RefUpdatePort}. */
export class RefUpdateCli implements RefUpdatePort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git update-ref --create-reflog -m <reason> <ref> <new> [<old>]`; `expectedOld === null`
   * passes the null id of the repository's object format (the ref must not exist).
   */
  async update(
    repo: RepositoryInfo,
    ref: UpdatableRef,
    newOid: Oid,
    expectedOld: Oid | null | undefined,
    reason: string,
    o?: CallOptions,
  ): AsyncResult<void> {
    const name = checkRef(ref);
    if (!name.ok) return name;
    const message = oneLine(reason);
    if (message === '') return err(invalidArgument('reflogReason', 'A reflog reason is required.'));
    let b = this.#ctx
      .git(repo)
      .sub('update-ref')
      .flag('--create-reflog')
      .opt('-m', message)
      .arg(name.value)
      .rev(oidRev(newOid));
    if (expectedOld !== undefined) b = b.rev(oidRev(expectedOld ?? nullOid(repo.objectFormat)));
    return this.#ctx.exec(b, o, casRules);
  }

  /** `git update-ref -d <ref> [<old>]`; deleting a missing ref without `expectedOld` succeeds. */
  async delete(
    repo: RepositoryInfo,
    ref: RefName,
    expectedOld?: Oid,
    o?: CallOptions,
  ): AsyncResult<void> {
    const name = checkRef(ref);
    if (!name.ok) return name;
    let b = this.#ctx.git(repo).sub('update-ref').flag('-d').arg(name.value);
    if (expectedOld !== undefined) b = b.rev(oidRev(expectedOld));
    return this.#ctx.exec(b, o, casRules);
  }

  /** `git symbolic-ref -m <reason> <ref> <target>`. */
  async symbolicUpdate(
    repo: RepositoryInfo,
    ref: UpdatableRef,
    target: RefName,
    o?: CallOptions,
  ): AsyncResult<void> {
    const name = checkRef(ref);
    if (!name.ok) return name;
    const t = parseRefName(target);
    if (!t.ok) return t;
    return this.#ctx.exec(
      this.#ctx
        .git(repo)
        .sub('symbolic-ref')
        .opt('-m', 'git-averse: symbolic-ref')
        .arg(name.value)
        .ref(t.value),
      o,
    );
  }

  #withIndex(b: GitCommandBuilder, indexFile: string | undefined): GitCommandBuilder {
    // GIT_INDEX_FILE is never inherited; it is set explicitly only for the backup index.
    return indexFile === undefined ? b : b.env({ GIT_INDEX_FILE: indexFile });
  }

  /** `git write-tree` (with `GIT_INDEX_FILE=<indexFile>` when given). */
  async writeTree(
    repo: RepositoryInfo,
    opts: { readonly indexFile?: string } = {},
    o?: CallOptions,
  ): AsyncResult<Oid> {
    const indexFile = checkIndexFile(this.#ctx, opts.indexFile);
    if (!indexFile.ok) return indexFile;
    const r = await this.#ctx.run(
      this.#withIndex(this.#ctx.git(repo).sub('write-tree'), indexFile.value),
      o,
    );
    if (!r.ok) return r;
    return oidFromOutput(r.value, 'write-tree');
  }

  /** `git read-tree [--reset] <treeish>` (with `GIT_INDEX_FILE` when given). */
  async readTree(
    repo: RepositoryInfo,
    treeish: Revspec | Oid,
    opts: { readonly reset?: boolean; readonly indexFile?: string },
    o?: CallOptions,
  ): AsyncResult<void> {
    const indexFile = checkIndexFile(this.#ctx, opts.indexFile);
    if (!indexFile.ok) return indexFile;
    let b = this.#ctx.git(repo).sub('read-tree');
    if (opts.reset === true) b = b.flag('--reset');
    const rev = parseRevspec(treeish);
    if (!rev.ok) return rev;
    b = b.rev(rev.value);
    return this.#ctx.exec(this.#withIndex(b, indexFile.value), o);
  }

  /**
   * `git commit-tree --no-gpg-sign [-p <parent>]... -F - <tree>`: plumbing commits (snapshots)
   * are never signed, so they never prompt for a passphrase.
   */
  async commitTree(
    repo: RepositoryInfo,
    tree: Oid,
    parents: readonly Oid[],
    message: string,
    o?: CallOptions,
  ): AsyncResult<Oid> {
    if (message.includes('\0')) {
      return err(invalidArgument('commitMessageNul', 'A commit message must not contain NUL.'));
    }
    let b = this.#ctx.git(repo).sub('commit-tree').flag('--no-gpg-sign');
    for (const p of parents) b = b.opt('-p', p);
    b = b.opt('-F', '-').stdin(message).rev(oidRev(tree));
    const r = await this.#ctx.run(b, o);
    if (!r.ok) return r;
    return oidFromOutput(r.value, 'commit-tree');
  }

  /** `git mktree -z` with `<mode> <type> <oid>\t<name>` records on stdin. */
  async mktree(
    repo: RepositoryInfo,
    entries: readonly TreeEntry[],
    o?: CallOptions,
  ): AsyncResult<Oid> {
    const records: string[] = [];
    for (const e of entries) {
      if (e.path.includes('/') || e.path === '' || e.path.includes('\0')) {
        return err(invalidArgument('mktreePath', 'A tree entry name must be a single component.'));
      }
      if (!treeModes[e.type].has(e.mode)) {
        return err(
          invalidArgument('mktreeMode', 'Mode {mode} does not fit a {type} entry.', {
            mode: e.mode,
            type: e.type,
          }),
        );
      }
      records.push(`${e.mode} ${e.type} ${e.oid}\t${e.path}\0`);
    }
    const r = await this.#ctx.run(
      this.#ctx.git(repo).sub('mktree').flag('-z').stdin(records.join('')),
      o,
    );
    if (!r.ok) return r;
    return oidFromOutput(r.value, 'mktree');
  }

  /** `git hash-object -w --stdin` (no filters: the bytes are stored as given). */
  async hashObject(
    repo: RepositoryInfo,
    data: Uint8Array,
    _opts: { readonly write: true },
    o?: CallOptions,
  ): AsyncResult<Oid> {
    const r = await this.#ctx.run(
      this.#ctx.git(repo).sub('hash-object').flag('-w').flag('--stdin').stdin(data),
      o,
    );
    if (!r.ok) return r;
    return oidFromOutput(r.value, 'hash-object');
  }

  /** `git update-index -q --refresh` (exit 1 for files needing an update is not an error). */
  async updateIndexRefresh(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void> {
    if (repo.worktree === null) return ok(undefined);
    return this.#ctx.exec(
      this.#ctx.git(repo).sub('update-index').flag('-q').flag('--refresh').expectExit(0, 1),
      o,
    );
  }
}
