/**
 * An in-memory git for the command pipeline's unit and property tests: object store (real git
 * object ids for blobs; content hashes for trees and commits), refs, HEAD, index and a worktree
 * kept in an `InMemoryFileSystem`. It implements exactly the ports the pipeline and the sample
 * handlers use; the remaining read ports come from an `InMemoryReadModel`.
 */
import { createHash } from 'node:crypto';

import {
  parseRepoRelativePath,
  unsafeOid,
  unsafeRefName,
  unsafeRepoId,
  unsafeRepoPath,
  type Blob,
  type Commit,
  type HeadState,
  type Oid,
  type Ref,
  type RepositoryInfo,
  type RepositoryOperationState,
  type StatusEntry,
  type StatusCode,
  type TreeEntry,
} from '@git-averse/domain';
import type { ObservableState } from '@git-averse/git-fixtures';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type ErrorCode,
  type Result,
} from '@git-averse/kernel';
import type {
  BlobPort,
  BranchPort,
  CommitLogPort,
  GitEngine,
  Pathspec,
  RefsPort,
  RefUpdatePort,
  RepositoryDiscoveryPort,
  ResetPort,
  StatusPort,
  WorkingTreePort,
} from '@git-averse/ports';
import { InMemoryFileSystem, InMemoryReadModel, scenarioBuilder } from '@git-averse/testing';

type GitObject =
  | { readonly type: 'blob'; readonly data: Uint8Array }
  | { readonly type: 'tree'; readonly entries: readonly TreeEntry[] }
  | {
      readonly type: 'commit';
      readonly tree: Oid;
      readonly parents: readonly Oid[];
      readonly message: string;
    };

interface IndexEntry {
  readonly oid: Oid;
  readonly mode: string;
}

const enc = new TextEncoder();
const dec = new TextDecoder();

export const fakeRoot = '/repo';
export const fakeGitDir = '/repo/.git';

function e(code: ErrorCode, fallback: string): Result<never> {
  return err(AppError.create({ code, message: { key: `fake.${code}`, fallback } }));
}

function sha1(text: string | Uint8Array): Oid {
  return unsafeOid(createHash('sha1').update(text).digest('hex'));
}

/** True when `path` is selected by `specs` (literal prefix match by path component). */
function selected(path: string, specs: readonly Pathspec[] | undefined): boolean {
  if (specs === undefined) return true;
  return specs.some((s) => s.path === '.' || path === s.path || path.startsWith(`${s.path}/`));
}

/** One scripted failure. */
export interface FakeFailure {
  readonly method: string;
  readonly code: ErrorCode;
}

/** The fake repository. */
export class FakeGit {
  readonly info: RepositoryInfo;
  readonly fs: InMemoryFileSystem;
  readonly objects = new Map<string, GitObject>();
  readonly refs = new Map<string, Oid>();
  head: { kind: 'branch'; ref: string } | { kind: 'detached'; oid: Oid } = {
    kind: 'branch',
    ref: 'refs/heads/main',
  };
  index = new Map<string, IndexEntry>();
  unmerged = false;
  opState: RepositoryOperationState = { kind: 'none' };
  /** Paths treated as ignored (exact or directory prefix). */
  readonly ignored = new Set<string>();
  /** Method names in call order (`refUpdate.update`, ...). */
  readonly calls: string[] = [];
  readonly #failures: FakeFailure[] = [];
  #tick = 0;
  readonly engine: GitEngine;

  constructor(opts: { readonly worktreeName?: string } = {}) {
    this.fs = new InMemoryFileSystem();
    const gitDir =
      opts.worktreeName === undefined ? fakeGitDir : `${fakeGitDir}/worktrees/${opts.worktreeName}`;
    this.info = {
      id: unsafeRepoId('fake-repo'),
      worktree: unsafeRepoPath(fakeRoot),
      gitDir: unsafeRepoPath(gitDir),
      commonDir: unsafeRepoPath(fakeGitDir),
      isBare: false,
      isShallow: false,
      objectFormat: 'sha1',
    };
    this.fs.seed({ [`${gitDir}/HEAD`]: 'ref: refs/heads/main\n', [`${fakeGitDir}/config`]: '' });
    this.engine = this.#buildEngine();
  }

  /** Makes the next call of `method` (e.g. `refUpdate.writeTree`) fail with `code`. */
  failNext(method: string, code: ErrorCode): void {
    this.#failures.push({ method, code });
  }

  // --- object store -------------------------------------------------------------------------

  putBlob(data: Uint8Array | string): Oid {
    const bytes = typeof data === 'string' ? enc.encode(data) : data;
    const header = enc.encode(`blob ${String(bytes.byteLength)}\0`);
    const all = new Uint8Array(header.byteLength + bytes.byteLength);
    all.set(header);
    all.set(bytes, header.byteLength);
    const oid = sha1(all);
    this.objects.set(oid, { type: 'blob', data: bytes });
    return oid;
  }

  putTree(entries: readonly TreeEntry[]): Oid {
    const sorted = [...entries].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    const oid = sha1(
      `tree\n${sorted.map((x) => `${x.mode} ${x.type} ${x.oid}\t${x.path}`).join('\n')}`,
    );
    this.objects.set(oid, { type: 'tree', entries: sorted });
    return oid;
  }

  putCommit(tree: Oid, parents: readonly Oid[], message: string): Oid {
    this.#tick++;
    const oid = sha1(`commit\n${tree}\n${parents.join(' ')}\n${String(this.#tick)}\n${message}`);
    this.objects.set(oid, { type: 'commit', tree, parents: [...parents], message });
    return oid;
  }

  /** Builds a commit of `files` on HEAD's branch (setup helper, not through the ports). */
  commitFiles(files: Readonly<Record<string, string>>, message = 'c'): Oid {
    for (const [p, c] of Object.entries(files)) {
      this.fs.seed({ [`${fakeRoot}/${p}`]: c });
      this.index.set(p, { oid: this.putBlob(c), mode: '100644' });
    }
    const tree = this.#treeFromIndex();
    const parent = this.headOid();
    const oid = this.putCommit(tree, parent === undefined ? [] : [parent], message);
    if (this.head.kind === 'branch') this.refs.set(this.head.ref, oid);
    else this.head = { kind: 'detached', oid };
    return oid;
  }

  headOid(): Oid | undefined {
    return this.head.kind === 'branch' ? this.refs.get(this.head.ref) : this.head.oid;
  }

  /** Flattened files (path → blob oid) of a tree. */
  flatten(tree: Oid, prefix = ''): Map<string, IndexEntry> {
    const out = new Map<string, IndexEntry>();
    const obj = this.objects.get(tree);
    if (obj?.type !== 'tree') return out;
    for (const x of obj.entries) {
      const path = prefix === '' ? x.path : `${prefix}/${x.path}`;
      if (x.type === 'tree') for (const [k, v] of this.flatten(x.oid, path)) out.set(k, v);
      else out.set(path, { oid: x.oid, mode: x.mode });
    }
    return out;
  }

  /** Worktree files (relative path → bytes), excluding `.git`. */
  worktreeFiles(): Map<string, Uint8Array> {
    const out = new Map<string, Uint8Array>();
    for (const f of this.fs.list()) {
      if (f.kind !== 'file') continue;
      if (!f.path.startsWith(`${fakeRoot}/`)) continue;
      const rel = f.path.slice(fakeRoot.length + 1);
      // Git never reports anything inside a `.git` directory (ours or a nested repository's).
      if (rel.split('/').includes('.git')) continue;
      const data = this.fs.peek(f.path);
      if (data !== undefined) out.set(rel, data);
    }
    return out;
  }

  /** The same four facts `observableState` reports for a real repository. */
  observable(): ObservableState {
    const head: ObservableState['head'] =
      this.head.kind === 'detached'
        ? { kind: 'detached', oid: this.head.oid }
        : this.refs.has(this.head.ref)
          ? { kind: 'branch', ref: this.head.ref, oid: this.refs.get(this.head.ref) ?? '' }
          : { kind: 'unborn', ref: this.head.ref };
    const refs: Record<string, string> = {};
    for (const [k, v] of [...this.refs].sort()) refs[k] = v;
    const index = [...this.index]
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([p, x]) => `${x.mode} ${x.oid} 0\t${p}`);
    const trackedHashes: Record<string, string> = {};
    const files = this.worktreeFiles();
    for (const p of [...this.index.keys()].sort()) {
      const data = files.get(p);
      if (data !== undefined) trackedHashes[p] = this.putBlob(data);
    }
    return { head, refs, index, trackedHashes };
  }

  // --- internals ----------------------------------------------------------------------------

  #fail(method: string): Result<never> | undefined {
    this.calls.push(method);
    const i = this.#failures.findIndex((f) => f.method === method);
    if (i < 0) return undefined;
    const [f] = this.#failures.splice(i, 1);
    return f === undefined ? undefined : e(f.code, `scripted failure of ${method}`);
  }

  #resolve(rev: string): Oid | undefined {
    if (rev === 'HEAD') return this.headOid();
    if (/^[0-9a-f]{40}$/.test(rev) && this.objects.has(rev)) return unsafeOid(rev);
    return this.refs.get(rev) ?? this.refs.get(`refs/heads/${rev}`);
  }

  #treeOf(rev: string): Oid | undefined {
    const oid = this.#resolve(rev);
    if (oid === undefined) return undefined;
    const obj = this.objects.get(oid);
    if (obj?.type === 'commit') return obj.tree;
    return obj?.type === 'tree' ? oid : undefined;
  }

  #treeFromFiles(files: ReadonlyMap<string, IndexEntry>): Oid {
    interface Dir {
      files: Map<string, IndexEntry>;
      dirs: Map<string, Dir>;
    }
    const root: Dir = { files: new Map(), dirs: new Map() };
    for (const [path, x] of files) {
      const parts = path.split('/');
      const last = parts.pop() ?? path;
      let d = root;
      for (const part of parts) {
        let next = d.dirs.get(part);
        if (next === undefined) {
          next = { files: new Map(), dirs: new Map() };
          d.dirs.set(part, next);
        }
        d = next;
      }
      d.files.set(last, x);
    }
    const write = (d: Dir): Oid => {
      const entries: TreeEntry[] = [];
      for (const [n, sub] of d.dirs) {
        entries.push({ path: rel(n), mode: '040000', type: 'tree', oid: write(sub) });
      }
      for (const [n, x] of d.files)
        entries.push({ path: rel(n), mode: x.mode, type: 'blob', oid: x.oid });
      return this.putTree(entries);
    };
    return write(root);
  }

  #treeFromIndex(): Oid {
    return this.#treeFromFiles(this.index);
  }

  #writeWorktree(
    files: ReadonlyMap<string, IndexEntry>,
    paths: readonly Pathspec[] | undefined,
  ): void {
    for (const [p, x] of files) {
      if (!selected(p, paths)) continue;
      const obj = this.objects.get(x.oid);
      if (obj?.type === 'blob') this.fs.seed({ [`${fakeRoot}/${p}`]: obj.data });
    }
  }

  #status(opts: {
    untracked: string;
    ignored?: boolean;
    paths?: readonly Pathspec[];
  }): StatusEntry[] {
    const headTree = this.headOid() === undefined ? undefined : this.#treeOf('HEAD');
    const headFiles =
      headTree === undefined ? new Map<string, IndexEntry>() : this.flatten(headTree);
    const work = this.worktreeFiles();
    const all = new Set([...headFiles.keys(), ...this.index.keys(), ...work.keys()]);
    const out: StatusEntry[] = [];
    for (const path of [...all].sort()) {
      if (!selected(path, opts.paths)) continue;
      const h = headFiles.get(path);
      const i = this.index.get(path);
      const w = work.get(path);
      const wOid = w === undefined ? undefined : this.putBlob(w);
      let x: StatusCode;
      let y: StatusCode;
      if (i === undefined && h === undefined) {
        const isIgnored = [...this.ignored].some((g) => path === g || path.startsWith(`${g}/`));
        if (isIgnored) {
          if (opts.ignored !== true) continue;
          x = '!';
          y = '!';
        } else {
          if (opts.untracked === 'no') continue;
          x = '?';
          y = '?';
        }
      } else {
        x = i === undefined ? 'D' : h === undefined ? 'A' : h.oid === i.oid ? '.' : 'M';
        y = i === undefined ? '.' : w === undefined ? 'D' : wOid === i.oid ? '.' : 'M';
        if (x === '.' && y === '.') continue;
      }
      const parsed = parseRepoRelativePath(path);
      if (!parsed.ok) continue;
      out.push({
        path: parsed.value,
        index: this.unmerged ? 'U' : x,
        worktree: this.unmerged ? 'U' : y,
        modes: {
          head: h?.mode ?? '000000',
          index: i?.mode ?? '000000',
          worktree: w === undefined ? '000000' : '100644',
        },
        pathLossy: false,
      });
    }
    return out;
  }

  #buildEngine(): GitEngine {
    const model = new InMemoryReadModel(
      scenarioBuilder({ path: fakeRoot })
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .build(),
    );
    const done = async <T>(
      method: string,
      f: () => Result<T> | Promise<Result<T>>,
    ): AsyncResult<T> => {
      const failed = this.#fail(method);
      return failed ?? (await f());
    };

    const discovery: RepositoryDiscoveryPort = {
      discover: () => done('discovery.discover', () => ok(this.info)),
      head: () =>
        done('discovery.head', (): Result<HeadState> => {
          if (this.head.kind === 'detached') return ok({ kind: 'detached', oid: this.head.oid });
          const ref = unsafeRefName(this.head.ref);
          const oid = this.refs.get(this.head.ref);
          return ok(oid === undefined ? { kind: 'unborn', ref } : { kind: 'branch', ref, oid });
        }),
      operationState: () => done('discovery.operationState', () => ok(this.opState)),
      init: () => done('discovery.init', () => e('Unsupported', 'init')),
    };

    const refs: RefsPort = {
      list: (_repo, opts) =>
        done('refs.list', () => {
          const pats = opts?.patterns;
          const out: Ref[] = [];
          for (const [name, oid] of [...this.refs].sort()) {
            if (name.startsWith('refs/git-averse/')) continue;
            if (
              pats !== undefined &&
              !pats.some((p) => name === p || name.startsWith(p.endsWith('/') ? p : `${p}/`))
            )
              continue;
            out.push({
              name: unsafeRefName(name),
              oid,
              objectType: 'commit',
              isHead: this.head.kind === 'branch' && this.head.ref === name,
            });
          }
          return ok(out);
        }),
      enrich: () => done('refs.enrich', () => ok([])),
      stashes: () => done('refs.stashes', () => ok([])),
    };

    const log: CommitLogPort = {
      ...model.log,
      commit: (_repo, oid) =>
        done('log.commit', (): Result<Commit> => {
          const obj = this.objects.get(oid);
          if (obj?.type !== 'commit') return e('NotFound', 'no such commit');
          const nl = obj.message.indexOf('\n');
          const subject = nl < 0 ? obj.message : obj.message.slice(0, nl);
          const body = nl < 0 ? '' : obj.message.slice(nl + 1).replace(/^\n/, '');
          const sig = { name: 'Fake', email: 'fake@example.com', time: 0, offsetMinutes: 0 };
          return ok({
            oid,
            tree: obj.tree,
            parents: obj.parents,
            author: sig,
            committer: sig,
            subject,
            body,
          });
        }),
      revParse: (_repo, rev) =>
        done('log.revParse', () => {
          const oid = this.#resolve(rev);
          return oid === undefined ? e('UnknownRevision', 'unknown revision') : ok(oid);
        }),
    };

    const blob: BlobPort = {
      ...model.blob,
      read: (_repo, rev, path) =>
        done('blob.read', () => {
          const tree = this.#treeOf(rev);
          if (tree === undefined) return e('UnknownRevision', 'unknown revision');
          const x = this.flatten(tree).get(path);
          const obj = x === undefined ? undefined : this.objects.get(x.oid);
          if (x === undefined || obj?.type !== 'blob') return e('NotFound', 'no such path');
          const blobValue: Blob = {
            oid: x.oid,
            size: obj.data.byteLength,
            bytes: obj.data,
            truncated: false,
            info: { size: obj.data.byteLength, isBinary: false },
          };
          return ok(blobValue);
        }),
      lsTree: (_repo, rev) =>
        done('blob.lsTree', () => {
          const tree = this.#treeOf(rev);
          const obj = tree === undefined ? undefined : this.objects.get(tree);
          if (obj?.type !== 'tree') return e('UnknownRevision', 'unknown revision');
          return ok(obj.entries);
        }),
    };

    const status: StatusPort = {
      status: (_repo, opts) =>
        done('status.status', () =>
          ok({
            head: { kind: 'unborn' },
            entries: this.#status(opts),
            operation: this.opState,
            untrackedMode: opts.untracked,
            truncated: false,
          }),
        ),
    };

    const refUpdate: RefUpdatePort = {
      update: (_repo, ref, newOid, expectedOld) =>
        done('refUpdate.update', () => {
          const name =
            ref === 'HEAD' ? (this.head.kind === 'branch' ? this.head.ref : 'HEAD') : ref;
          const current = name === 'HEAD' ? this.headOid() : this.refs.get(name);
          if (expectedOld === null && current !== undefined)
            return e('PreconditionFailed', 'exists');
          if (expectedOld !== undefined && expectedOld !== null && current !== expectedOld) {
            return e('PreconditionFailed', 'ref changed');
          }
          if (name === 'HEAD') this.head = { kind: 'detached', oid: newOid };
          else this.refs.set(name, newOid);
          return ok(undefined);
        }),
      delete: (_repo, ref, expectedOld) =>
        done('refUpdate.delete', () => {
          const current = this.refs.get(ref);
          if (expectedOld !== undefined && current !== expectedOld)
            return e('PreconditionFailed', 'ref changed');
          this.refs.delete(ref);
          return ok(undefined);
        }),
      symbolicUpdate: (_repo, _ref, target) =>
        done('refUpdate.symbolicUpdate', () => {
          this.head = { kind: 'branch', ref: target };
          return ok(undefined);
        }),
      writeTree: () =>
        done('refUpdate.writeTree', () =>
          this.unmerged ? e('Conflict', 'unmerged') : ok(this.#treeFromIndex()),
        ),
      readTree: (_repo, treeish) =>
        done('refUpdate.readTree', () => {
          const tree = this.#treeOf(treeish);
          if (tree === undefined) return e('UnknownRevision', 'unknown tree');
          this.index = this.flatten(tree);
          this.unmerged = false;
          return ok(undefined);
        }),
      commitTree: (_repo, tree, parents, message) =>
        done('refUpdate.commitTree', () => ok(this.putCommit(tree, parents, message))),
      mktree: (_repo, entries) => done('refUpdate.mktree', () => ok(this.putTree(entries))),
      hashObject: (_repo, data) => done('refUpdate.hashObject', () => ok(this.putBlob(data))),
      updateIndexRefresh: () => done('refUpdate.updateIndexRefresh', () => ok(undefined)),
    };

    const unsupported = (name: string) => () => done(name, () => e('Unsupported', name));
    const workingTree: WorkingTreePort = {
      stage: (_repo, paths) =>
        done('workingTree.stage', () => {
          const specs = paths === 'all' ? undefined : paths;
          const work = this.worktreeFiles();
          for (const [p, data] of work) {
            if (selected(p, specs))
              this.index.set(p, {
                oid: this.putBlob(data),
                mode: this.index.get(p)?.mode ?? '100644',
              });
          }
          for (const p of [...this.index.keys()])
            if (selected(p, specs) && !work.has(p)) this.index.delete(p);
          return ok(undefined);
        }),
      unstage: unsupported('workingTree.unstage'),
      applyPatch: unsupported('workingTree.applyPatch'),
      discard: (_repo, paths) =>
        done('workingTree.discard', () => {
          this.#writeWorktree(this.index, paths);
          return ok(undefined);
        }),
      clean: unsupported('workingTree.clean'),
      restore: (_repo, rev, paths, sides) =>
        done('workingTree.restore', () => {
          const tree = this.#treeOf(rev);
          if (tree === undefined) return e('UnknownRevision', 'unknown revision');
          const files = this.flatten(tree);
          for (const s of paths) {
            if (![...files.keys()].some((p) => selected(p, [s])))
              return e('NotFound', `pathspec ${s.path} did not match`);
          }
          if (sides.worktree) this.#writeWorktree(files, paths);
          if (sides.staged)
            for (const [p, x] of files) if (selected(p, paths)) this.index.set(p, x);
          return ok(undefined);
        }),
      removeFromIndex: unsupported('workingTree.removeFromIndex'),
    };

    const reset: ResetPort = {
      reset: (_repo, opts) =>
        done('reset.reset', async () => {
          const target = this.#resolve(opts.target);
          const tree = target === undefined ? undefined : this.#treeOf(target);
          if (target === undefined || tree === undefined)
            return e('UnknownRevision', 'unknown revision');
          if (this.head.kind === 'branch') this.refs.set(this.head.ref, target);
          else this.head = { kind: 'detached', oid: target };
          if (opts.mode === 'soft') return ok(undefined);
          const files = this.flatten(tree);
          if (opts.mode === 'hard') {
            const removed = [...this.index.keys()].filter((p) => !files.has(p));
            this.index = files;
            for (const p of removed) {
              const r = await this.fs.remove(`${fakeRoot}/${p}`, { recursive: false });
              if (!r.ok) return r;
            }
            this.#writeWorktree(files, undefined);
            return ok(undefined);
          }
          this.index = files;
          return ok(undefined);
        }),
    };

    const branch: BranchPort = {
      create: unsupported('branch.create'),
      delete: unsupported('branch.delete'),
      rename: unsupported('branch.rename'),
      setUpstream: unsupported('branch.setUpstream'),
      checkout: (_repo, opts) =>
        done('branch.checkout', () => {
          const target = this.#resolve(opts.target);
          const tree = target === undefined ? undefined : this.#treeOf(target);
          if (target === undefined || tree === undefined) return e('UnknownRevision', 'unknown');
          this.head = { kind: 'detached', oid: target };
          this.index = this.flatten(tree);
          this.#writeWorktree(this.index, undefined);
          return ok({ kind: 'detached' as const, oid: target });
        }),
    };

    return {
      capabilities: model.capabilities,
      discovery,
      graph: model.graph,
      log,
      refs,
      status,
      diff: model.diff,
      blob,
      history: model.history,
      config: model.config,
      refUpdate,
      workingTree,
      reset,
      branch,
      dispose: () => Promise.resolve(),
    };
  }
}

function rel(name: string): TreeEntry['path'] {
  const p = parseRepoRelativePath(name);
  if (!p.ok) throw new Error(`bad name ${name}`);
  return p.value;
}

/** Decodes bytes as UTF-8 (test helper). */
export function text(bytes: Uint8Array | undefined): string | undefined {
  return bytes === undefined ? undefined : dec.decode(bytes);
}
