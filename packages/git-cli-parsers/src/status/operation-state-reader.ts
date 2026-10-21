import {
  joinRepoPath,
  parseRepoRelativePath,
  type Oid,
  type RefName,
  type RepoRelativePath,
  type RepositoryInfo,
  type RepositoryOperationState,
} from '@git-averse/domain';
import {
  abortReason,
  err,
  invariant,
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import { parseError } from '../internal/errors.js';
import { oidValue, refNameValue } from '../internal/values.js';

const PARSER = 'operation state';

/**
 * The file system access the reader needs: the `readText` and `stat` members of ports'
 * `FileSystemPort` (which this package may not import; any `FileSystemPort` satisfies it).
 * `readText` returns Err with `NotFound` for a missing file; `stat` returns `null`.
 */
export interface OperationStateFileSystem {
  readText(path: string, o?: CallOptions): AsyncResult<string>;
  stat(path: string, o?: CallOptions): AsyncResult<{ readonly kind: string } | null>;
}

const names = [
  'rebase-merge',
  'rebase-merge/interactive',
  'rebase-merge/onto',
  'rebase-merge/head-name',
  'rebase-merge/msgnum',
  'rebase-merge/end',
  'rebase-apply',
  'rebase-apply/onto',
  'rebase-apply/head-name',
  'rebase-apply/next',
  'rebase-apply/last',
  'MERGE_HEAD',
  'CHERRY_PICK_HEAD',
  'REVERT_HEAD',
  'BISECT_START',
] as const;
type StateFile = (typeof names)[number];

const relPaths = new Map<StateFile, RepoRelativePath>(
  names.map((n) => {
    const r = parseRepoRelativePath(n);
    invariant(r.ok, `state file name ${n}`);
    return [n, r.value];
  }),
);

type Read<T> = Promise<Result<T>>;

/**
 * Derives the in-progress operation of a worktree from the state files git keeps in its git
 * directory (`RepositoryInfo.gitDir`, per worktree), as `git status` does.
 *
 * Precedence when several are present: rebase (`rebase-merge/` = interactive or merge backend,
 * `rebase-apply/` = apply backend, also used by `git am`), then merge (`MERGE_HEAD`, every
 * line a head), cherry-pick (`CHERRY_PICK_HEAD`), revert (`REVERT_HEAD`), bisect
 * (`BISECT_START`). Rebase progress (`current`/`total`), `onto` and `headName` are reported
 * when their files exist; `headName` is omitted for a detached rebase.
 *
 * Cancellation: `o.signal` is checked before every file access and passed to the file system;
 * an abort returns Err with Cancelled (or Timeout).
 */
export class OperationStateReader {
  readonly #fs: OperationStateFileSystem;

  constructor(fs: OperationStateFileSystem) {
    this.#fs = fs;
  }

  /**
   * @returns the operation state, Err with ParseError when a state file has unexpected
   *   content, or the file system's error (other than NotFound) such as Io.
   */
  async read(repo: RepositoryInfo, o?: CallOptions): AsyncResult<RepositoryOperationState> {
    const rebase = await this.#rebase(repo, 'rebase-merge', o);
    if (!rebase.ok) return rebase;
    if (rebase.value !== undefined) return ok(rebase.value);
    const apply = await this.#rebase(repo, 'rebase-apply', o);
    if (!apply.ok) return apply;
    if (apply.value !== undefined) return ok(apply.value);

    const merge = await this.#text(repo, 'MERGE_HEAD', o);
    if (!merge.ok) return merge;
    if (merge.value !== undefined) {
      const heads: Oid[] = [];
      for (const line of merge.value.split('\n')) {
        if (line.trim() === '') continue;
        const oid = oidValue(PARSER, line.trim());
        if (!oid.ok) return oid;
        heads.push(oid.value);
      }
      return ok({ kind: 'merge', heads });
    }
    for (const [file, kind] of [
      ['CHERRY_PICK_HEAD', 'cherryPick'],
      ['REVERT_HEAD', 'revert'],
    ] as const) {
      const head = await this.#oid(repo, file, o);
      if (!head.ok) return head;
      if (head.value !== undefined) return ok({ kind, head: head.value });
    }
    const bisect = await this.#exists(repo, 'BISECT_START', o);
    if (!bisect.ok) return bisect;
    return ok(bisect.value ? { kind: 'bisect' } : { kind: 'none' });
  }

  async #rebase(
    repo: RepositoryInfo,
    dir: 'rebase-merge' | 'rebase-apply',
    o: CallOptions | undefined,
  ): Read<RepositoryOperationState | undefined> {
    const present = await this.#exists(repo, dir, o);
    if (!present.ok) return present;
    if (!present.value) return ok(undefined);
    const merge = dir === 'rebase-merge';
    let interactive = false;
    if (merge) {
      const i = await this.#exists(repo, 'rebase-merge/interactive', o);
      if (!i.ok) return i;
      interactive = i.value;
    }
    const onto = await this.#oid(repo, merge ? 'rebase-merge/onto' : 'rebase-apply/onto', o);
    if (!onto.ok) return onto;
    const headName = await this.#headName(
      repo,
      merge ? 'rebase-merge/head-name' : 'rebase-apply/head-name',
      o,
    );
    if (!headName.ok) return headName;
    const current = await this.#number(
      repo,
      merge ? 'rebase-merge/msgnum' : 'rebase-apply/next',
      o,
    );
    if (!current.ok) return current;
    const total = await this.#number(repo, merge ? 'rebase-merge/end' : 'rebase-apply/last', o);
    if (!total.ok) return total;
    return ok({
      kind: 'rebase',
      interactive,
      ...(onto.value === undefined ? {} : { onto: onto.value }),
      ...(headName.value === undefined ? {} : { headName: headName.value }),
      ...(current.value === undefined ? {} : { current: current.value }),
      ...(total.value === undefined ? {} : { total: total.value }),
    });
  }

  #path(repo: RepositoryInfo, file: StateFile): string {
    const rel = relPaths.get(file);
    invariant(rel !== undefined, `unknown state file ${file}`);
    return joinRepoPath(repo.gitDir, rel);
  }

  async #exists(repo: RepositoryInfo, file: StateFile, o: CallOptions | undefined): Read<boolean> {
    const aborted = checkAbort(o);
    if (aborted !== undefined) return err(aborted);
    const st = await this.#fs.stat(this.#path(repo, file), o);
    if (!st.ok) return st.error.code === 'NotFound' ? ok(false) : st;
    return ok(st.value !== null);
  }

  /** The file's text, or `undefined` when it does not exist. */
  async #text(
    repo: RepositoryInfo,
    file: StateFile,
    o: CallOptions | undefined,
  ): Read<string | undefined> {
    const aborted = checkAbort(o);
    if (aborted !== undefined) return err(aborted);
    const r = await this.#fs.readText(this.#path(repo, file), o);
    if (r.ok) return r;
    return r.error.code === 'NotFound' ? ok(undefined) : r;
  }

  async #oid(
    repo: RepositoryInfo,
    file: StateFile,
    o: CallOptions | undefined,
  ): Read<Oid | undefined> {
    const t = await this.#text(repo, file, o);
    if (!t.ok) return t;
    if (t.value === undefined) return ok(undefined);
    // CHERRY_PICK_HEAD and friends hold one id and a newline.
    const first = t.value.split('\n')[0]?.trim() ?? '';
    return oidValue(PARSER, first);
  }

  async #headName(
    repo: RepositoryInfo,
    file: StateFile,
    o: CallOptions | undefined,
  ): Read<RefName | undefined> {
    const t = await this.#text(repo, file, o);
    if (!t.ok) return t;
    if (t.value === undefined) return ok(undefined);
    const name = t.value.trim();
    if (name === '' || name === 'detached HEAD') return ok(undefined);
    return refNameValue(PARSER, name);
  }

  async #number(
    repo: RepositoryInfo,
    file: StateFile,
    o: CallOptions | undefined,
  ): Read<number | undefined> {
    const t = await this.#text(repo, file, o);
    if (!t.ok) return t;
    if (t.value === undefined) return ok(undefined);
    const text = t.value.trim();
    if (!/^\d{1,9}$/.test(text))
      return err(parseError(PARSER, 'state file is not a number', { near: text }));
    return ok(Number(text));
  }
}

function checkAbort(o: CallOptions | undefined): AppError | undefined {
  const signal = o?.signal;
  return signal?.aborted === true ? abortReason(signal) : undefined;
}
