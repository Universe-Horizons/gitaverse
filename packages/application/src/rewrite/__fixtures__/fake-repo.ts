/**
 * Unit-test support: a small in-memory repository model (commits, refs, HEAD, `ORIG_HEAD`,
 * operation state, index tree, status, config) with read and write ports that keep it
 * consistent, a command context and a session view over it, and scriptable rewrite ports.
 * Every mutating call is logged in `calls`; `failNext(method, error)` makes the next call of a
 * method fail.
 */
import {
  parseOid,
  parseRefName,
  parseRepoPath,
  type Commit,
  type CommitSummary,
  type ConfigEntry,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
  type RepoPath,
  type RepositoryInfo,
  type RepositoryOperationState,
  type StatusEntry,
} from '@git-averse/domain';
import {
  AppError,
  EventBus,
  createResultStream,
  err,
  ok,
  type AsyncResult,
  type ErrorCode,
  type Result,
} from '@git-averse/kernel';
import type { GitEngine, ReadEngine, WriteEngine } from '@git-averse/ports';
import { RecordingLogger } from '@git-averse/testing';

import type { CommandContext } from '../../commands/index.js';
import { GenerationClock, type RepoEventMap, type RepositorySession } from '../../session/index.js';
import type { RewritePorts } from '../ports.js';

/** A deterministic 40-hex object id for a label. */
export function oidOf(label: string): string {
  let out = '';
  for (let lane = 0; lane < 5; lane++) {
    let h = (0x811c9dc5 ^ (lane * 0x9e3779b9)) >>> 0;
    for (let i = 0; i < label.length; i++) h = Math.imul(h ^ label.charCodeAt(i), 0x01000193) >>> 0;
    out += h.toString(16).padStart(8, '0');
  }
  return out;
}

function must<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

const sig = { name: 'A', email: 'a@example.invalid', time: 1, tz: '+0000' };

/** A fake error with a code. */
export function fakeError(code: ErrorCode, fallback = code): AppError {
  return AppError.create({ code, message: { key: `fake.${code}`, fallback } });
}

interface FakeCommit {
  readonly oid: string;
  readonly parents: readonly string[];
  readonly subject: string;
  readonly tree: string;
}

/** The in-memory repository. */
export class FakeRepo {
  readonly info: RepositoryInfo;
  readonly commits = new Map<string, FakeCommit>();
  readonly refs = new Map<string, string>();
  readonly upstreams = new Map<string, string>();
  readonly worktreePaths = new Map<string, string>();
  readonly remoteContains = new Map<string, readonly string[]>();
  head: { kind: 'branch' | 'detached' | 'unborn'; ref?: string; oid?: string } = {
    kind: 'unborn',
    ref: 'refs/heads/main',
  };
  origHead: string | undefined;
  op: RepositoryOperationState = { kind: 'none' };
  /** The index tree; `null` while unmerged. */
  index: string | null = null;
  status: StatusEntry[] = [];
  config: ConfigEntry[] = [];
  readonly calls: string[] = [];
  readonly #failures = new Map<string, AppError[]>();
  readonly logger = new RecordingLogger();

  constructor(o: { readonly bare?: boolean; readonly worktree?: string } = {}) {
    const root = must(parseRepoPath(o.worktree ?? '/repo'));
    const gitDir = must(parseRepoPath(`${o.worktree ?? '/repo'}/.git`));
    this.info = {
      // A repository id is any non-empty string; the fake uses a fixed one.
      id: 'fake-repo' as RepositoryInfo['id'],
      worktree: o.bare === true ? null : root,
      gitDir,
      commonDir: gitDir,
      isBare: o.bare === true,
      isShallow: false,
      objectFormat: 'sha1',
    };
  }

  /** Adds a commit (parents by label) and returns its id; the first commit starts `main`. */
  commit(label: string, parents: readonly string[] = [], subject = label): string {
    const oid = oidOf(label);
    this.commits.set(oid, {
      oid,
      parents: parents.map((p) => this.oid(p)),
      subject,
      tree: oidOf(`tree:${label}`),
    });
    if (this.head.kind === 'unborn') {
      this.head = { kind: 'branch', ref: 'refs/heads/main', oid };
      this.refs.set('refs/heads/main', oid);
      this.index = this.treeOf(oid);
    }
    return oid;
  }

  /** The id of a label (or an id as is). */
  oid(labelOrOid: string): string {
    return /^[0-9a-f]{40}$/.test(labelOrOid) ? labelOrOid : oidOf(labelOrOid);
  }

  treeOf(oid: string): string {
    return this.commits.get(oid)?.tree ?? oidOf(`tree:${oid}`);
  }

  /** Sets HEAD on a branch (created at `at` when given). */
  onBranch(name: string, at?: string): this {
    const ref = `refs/heads/${name}`;
    if (at !== undefined) this.refs.set(ref, this.oid(at));
    const oid = this.refs.get(ref);
    this.head = { kind: 'branch', ref, ...(oid === undefined ? {} : { oid }) };
    if (oid !== undefined) this.index = this.treeOf(oid);
    return this;
  }

  /** Detaches HEAD at a commit. */
  detach(at: string): this {
    const oid = this.oid(at);
    this.head = { kind: 'detached', oid };
    this.index = this.treeOf(oid);
    return this;
  }

  /** Moves HEAD's branch (or detached HEAD) to `oid`. */
  moveHead(oid: string): void {
    if (this.head.kind === 'branch' && this.head.ref !== undefined)
      this.refs.set(this.head.ref, oid);
    this.head = { ...this.head, oid };
    this.index = this.treeOf(oid);
  }

  /** The next call of `method` (`port.method`) fails with `error`. */
  failNext(method: string, error: AppError): void {
    const list = this.#failures.get(method) ?? [];
    list.push(error);
    this.#failures.set(method, list);
  }

  #fail(method: string): AppError | undefined {
    const list = this.#failures.get(method);
    const e = list?.shift();
    if (list?.length === 0) this.#failures.delete(method);
    return e;
  }

  #record(method: string, detail: string): AppError | undefined {
    this.calls.push(detail === '' ? method : `${method} ${detail}`);
    return this.#fail(method);
  }

  resolve(rev: string): string | undefined {
    if (rev === 'HEAD') return this.head.oid;
    if (rev === 'ORIG_HEAD') return this.origHead;
    if (/^[0-9a-f]{40}$/.test(rev)) return this.commits.has(rev) ? rev : undefined;
    for (const c of [rev, `refs/heads/${rev}`, `refs/tags/${rev}`, `refs/remotes/${rev}`]) {
      const v = this.refs.get(c);
      if (v !== undefined) return v;
    }
    return undefined;
  }

  /** Every commit reachable from `oid` (including it). */
  ancestors(oid: string): Set<string> {
    const seen = new Set<string>();
    const stack = [oid];
    while (stack.length > 0) {
      const o = stack.pop();
      if (o === undefined || seen.has(o)) continue;
      seen.add(o);
      for (const p of this.commits.get(o)?.parents ?? []) stack.push(p);
    }
    return seen;
  }

  #headState(): HeadState {
    const h = this.head;
    return {
      kind: h.kind,
      ...(h.ref === undefined || h.kind === 'detached' ? {} : { ref: must(parseRefName(h.ref)) }),
      ...(h.oid === undefined ? {} : { oid: must(parseOid(h.oid)) }),
    };
  }

  #commit(oid: string): Commit | undefined {
    const c = this.commits.get(oid);
    if (c === undefined) return undefined;
    return {
      oid: must(parseOid(c.oid)),
      tree: must(parseOid(c.tree)),
      parents: c.parents.map((p) => must(parseOid(p))),
      author: sig,
      committer: sig,
      subject: c.subject,
      body: '',
    } as unknown as Commit;
  }

  #refList(patterns: readonly string[] | undefined): Ref[] {
    const out: Ref[] = [];
    for (const [name, oid] of [...this.refs].sort(([a], [b]) => (a < b ? -1 : 1))) {
      if (
        patterns !== undefined &&
        !patterns.some((p) => name === p || name.startsWith(p.endsWith('/') ? p : `${p}/`))
      ) {
        continue;
      }
      const upstream = this.upstreams.get(name);
      const wt = this.worktreePaths.get(name);
      out.push({
        name: must(parseRefName(name)),
        oid: must(parseOid(oid)),
        objectType: 'commit',
        isHead: this.head.kind === 'branch' && this.head.ref === name,
        ...(upstream === undefined ? {} : { upstream: must(parseRefName(upstream)) }),
        ...(wt === undefined ? {} : { worktreePath: wt }),
      });
    }
    return out;
  }

  #search(range: string, limit: number) {
    return createResultStream<CommitSummary>(async (push, signal) => {
      const parts = range.split('..');
      const from = parts.length > 1 ? parts[0] : undefined;
      const tip = this.resolve(parts.at(-1) ?? 'HEAD');
      if (tip === undefined) return err(fakeError('UnknownRevision'));
      const exclude =
        from === undefined ? new Set<string>() : this.ancestors(this.resolve(from) ?? '');
      const order: string[] = [];
      const queue = [tip];
      const seen = new Set<string>();
      while (queue.length > 0) {
        const o = queue.shift();
        if (o === undefined || seen.has(o) || exclude.has(o)) continue;
        seen.add(o);
        order.push(o);
        for (const p of this.commits.get(o)?.parents ?? []) queue.push(p);
      }
      let count = 0;
      for (const o of order.slice(0, limit)) {
        if (signal.aborted) break;
        const c = this.commits.get(o);
        if (c === undefined) continue;
        await push({
          oid: must(parseOid(c.oid)),
          parents: c.parents.map((p) => must(parseOid(p))),
          author: sig,
          subject: c.subject,
        } as unknown as CommitSummary);
        count++;
      }
      return ok({ count, partial: false });
    });
  }

  /** The read and write ports over the model (ports the tests do not use are absent). */
  engine(): ReadEngine & WriteEngine & GitEngine {
    const fail = <T>(e: AppError | undefined, f: () => Result<T>): AsyncResult<T> =>
      Promise.resolve(e === undefined ? f() : err(e));
    const unknownRev = () => err(fakeError('UnknownRevision'));
    const engine = {
      capabilities: {
        version: { major: 2, minor: 43, patch: 0, raw: '2.43.0' },
        aheadBehindFormat: true,
        reftable: false,
        fsmonitorBuiltin: false,
        sparseCone: true,
        executable: '/usr/bin/git',
      },
      discovery: {
        discover: () => Promise.resolve(ok(this.info)),
        head: () => fail(this.#fail('discovery.head'), () => ok(this.#headState())),
        operationState: () => fail(this.#fail('discovery.operationState'), () => ok(this.op)),
        init: () => Promise.resolve(err(fakeError('Unsupported'))),
      },
      log: {
        commit: (_r: unknown, oid: string) =>
          fail(this.#fail('log.commit'), () => {
            const c = this.#commit(oid);
            return c === undefined ? err(fakeError('NotFound')) : ok(c);
          }),
        commits: (_r: unknown, oids: readonly string[]) =>
          fail(this.#fail('log.commits'), () => {
            const out: Commit[] = [];
            for (const o of oids) {
              const c = this.#commit(o);
              if (c === undefined) return err(fakeError('NotFound'));
              out.push(c);
            }
            return ok(out);
          }),
        revParse: (_r: unknown, rev: string) =>
          fail(this.#fail('log.revParse'), () => {
            const v = this.resolve(rev);
            return v === undefined ? unknownRev() : ok(must(parseOid(v)));
          }),
        isAncestor: (_r: unknown, a: string, b: string) =>
          fail(this.#fail('log.isAncestor'), () => {
            const x = this.resolve(a);
            const y = this.resolve(b);
            if (x === undefined || y === undefined) return unknownRev();
            return ok(this.ancestors(y).has(x));
          }),
        mergeBase: (_r: unknown, a: string, b: string) =>
          fail(this.#fail('log.mergeBase'), () => {
            const x = this.resolve(a);
            const y = this.resolve(b);
            if (x === undefined || y === undefined) return unknownRev();
            const ys = this.ancestors(y);
            const queue = [x];
            const seen = new Set<string>();
            while (queue.length > 0) {
              const o = queue.shift();
              if (o === undefined || seen.has(o)) continue;
              seen.add(o);
              if (ys.has(o)) return ok(must(parseOid(o)));
              for (const p of this.commits.get(o)?.parents ?? []) queue.push(p);
            }
            return ok(null);
          }),
        search: (_r: unknown, q: { refs?: readonly string[] | 'all'; limit?: number }) => {
          const range = q.refs === undefined || q.refs === 'all' ? 'HEAD' : (q.refs[0] ?? 'HEAD');
          const e = this.#fail('log.search');
          if (e !== undefined)
            return createResultStream<CommitSummary>(() => Promise.resolve(err(e)));
          return this.#search(range, q.limit ?? Number.MAX_SAFE_INTEGER);
        },
        containingRefs: (_r: unknown, oid: string) =>
          fail(this.#fail('log.containingRefs'), () =>
            ok((this.remoteContains.get(oid) ?? []).map((n) => must(parseRefName(n)))),
          ),
      },
      refs: {
        list: (_r: unknown, o?: { patterns?: readonly string[] }) =>
          fail(this.#fail('refs.list'), () => ok(this.#refList(o?.patterns))),
        enrich: () => Promise.resolve(ok([])),
        stashes: () => Promise.resolve(ok([])),
      },
      status: {
        status: (_r: unknown, o?: { paths?: readonly { path: string }[] }) =>
          fail(this.#fail('status.status'), () => {
            const paths = o?.paths?.map((p) => p.path);
            const entries =
              paths === undefined ? this.status : this.status.filter((e) => paths.includes(e.path));
            return ok({
              head: this.#headState(),
              entries,
              operation: this.op,
              untrackedMode: 'all' as const,
              truncated: false,
            });
          }),
      },
      config: {
        list: () => fail(this.#fail('config.list'), () => ok([...this.config])),
        get: (_r: unknown, key: string) =>
          Promise.resolve(ok(this.config.filter((e) => e.key === key).at(-1)?.value ?? null)),
        set: (_r: unknown, key: string, value: string) =>
          fail(this.#record('config.set', `${key}=${value}`), () => {
            this.config = this.config.filter((e) => !(e.key === key && e.scope === 'local'));
            this.config.push({ key, value, scope: 'local', origin: 'file:.git/config' });
            return ok(undefined);
          }),
        unset: (_r: unknown, key: string) =>
          fail(this.#record('config.unset', key), () => {
            this.config = this.config.filter((e) => !(e.key === key && e.scope === 'local'));
            return ok(undefined);
          }),
      },
      reset: {
        reset: (_r: unknown, o: { target: string; mode: string }) =>
          fail(this.#record('reset', `${o.mode} ${o.target}`), () => {
            const t = this.resolve(o.target);
            if (t === undefined) return unknownRev();
            this.moveHead(t);
            return ok(undefined);
          }),
      },
      branch: {
        checkout: (_r: unknown, o: { target: string; detach?: boolean }) =>
          fail(
            this.#record('checkout', `${o.target}${o.detach === true ? ' --detach' : ''}`),
            () => {
              const isBranch = this.refs.has(o.target) && o.target.startsWith('refs/heads/');
              const oid = this.resolve(o.target);
              if (oid === undefined) return unknownRev();
              if (isBranch && o.detach !== true) this.head = { kind: 'branch', ref: o.target, oid };
              else this.head = { kind: 'detached', oid };
              this.index = this.treeOf(oid);
              return ok(this.#headState());
            },
          ),
        create: (_r: unknown, o: { name: string; startPoint?: string; checkout?: boolean }) =>
          fail(this.#record('branch.create', o.name), () => {
            if (this.refs.has(o.name)) return err(fakeError('PreconditionFailed'));
            const oid = this.resolve(o.startPoint ?? 'HEAD');
            if (oid === undefined) return unknownRev();
            this.refs.set(o.name, oid);
            if (o.checkout === true) this.head = { kind: 'branch', ref: o.name, oid };
            return ok(this.#refList([o.name])[0]);
          }),
        delete: (_r: unknown, o: { name: string }) =>
          fail(this.#record('branch.delete', o.name), () => {
            if (!this.refs.delete(o.name)) return err(fakeError('NotFound'));
            return ok(undefined);
          }),
        rename: () => Promise.resolve(err(fakeError('Unsupported'))),
        setUpstream: () => Promise.resolve(err(fakeError('Unsupported'))),
      },
      tag: {
        create: (_r: unknown, o: { name: string; target?: string }) =>
          fail(this.#record('tag.create', o.name), () => {
            if (this.refs.has(o.name)) return err(fakeError('PreconditionFailed'));
            const oid = this.resolve(o.target ?? 'HEAD');
            if (oid === undefined) return unknownRev();
            this.refs.set(o.name, oid);
            return ok(this.#refList([o.name])[0]);
          }),
        delete: () => Promise.resolve(err(fakeError('Unsupported'))),
      },
      refUpdate: {
        update: (_r: unknown, ref: string, to: string, expected: string | null | undefined) =>
          fail(this.#record('update-ref', `${ref} ${to}`), () => {
            const have = ref === 'HEAD' ? (this.head.oid ?? null) : (this.refs.get(ref) ?? null);
            if (expected !== undefined && have !== expected) {
              return err(fakeError('PreconditionFailed'));
            }
            if (ref === 'HEAD') this.head = { ...this.head, oid: to };
            else this.refs.set(ref, to);
            return ok(undefined);
          }),
        delete: (_r: unknown, ref: string, expected?: string) =>
          fail(this.#record('delete-ref', ref), () => {
            if (expected !== undefined && this.refs.get(ref) !== expected) {
              return err(fakeError('PreconditionFailed'));
            }
            this.refs.delete(ref);
            return ok(undefined);
          }),
        readTree: (_r: unknown, tree: string, o: { reset?: boolean }) =>
          fail(this.#record('read-tree', `${o.reset === true ? '--reset ' : ''}${tree}`), () => {
            this.index = tree === 'HEAD' ? this.treeOf(this.head.oid ?? '') : tree;
            return ok(undefined);
          }),
        writeTree: () =>
          fail(this.#fail('write-tree'), () =>
            this.index === null ? err(fakeError('Conflict')) : ok(must(parseOid(this.index))),
          ),
      },
      workingTree: {
        discard: (_r: unknown, paths: readonly { path: string }[]) =>
          fail(this.#record('discard', paths.map((p) => p.path).join(',')), () => ok(undefined)),
        clean: (_r: unknown, paths: readonly { path: string }[]) =>
          fail(this.#record('clean', paths.map((p) => p.path).join(',')), () => ok(undefined)),
      },
      dispose: () => Promise.resolve(),
    };
    // A partial engine: the ports the rewrite code calls, with the shapes the tests need.
    return engine as unknown as ReadEngine & WriteEngine & GitEngine;
  }

  /** A session view over the model (what the services and handlers read). */
  session(o: { readonly engine?: GitEngine } = {}): RepositorySession & {
    readonly refreshes: string[][];
  } {
    const refreshes: string[][] = [];
    const session = {
      id: this.info.id,
      info: this.info,
      engine: o.engine ?? this.engine(),
      generations: new GenerationClock(),
      events: new EventBus<RepoEventMap>(),
      logger: this.logger,
      refreshes,
      refresh: {
        forceRefresh: (areas: readonly string[]) => {
          refreshes.push([...areas]);
          return Promise.resolve();
        },
      },
    };
    // The members the rewrite code reads; the brand and the rest are not needed by it.
    return session as unknown as RepositorySession & { readonly refreshes: string[][] };
  }

  /** A command context over the model. */
  ctx(
    o: { readonly signal?: AbortSignal; readonly session?: RepositorySession } = {},
  ): CommandContext {
    const session = o.session ?? this.session();
    return {
      session,
      engine: session.engine as ReadEngine & WriteEngine,
      signal: o.signal ?? new AbortController().signal,
      output: () => undefined,
      progress: () => undefined,
      logger: this.logger,
    };
  }
}

/** A path of the fake worktree. */
export function abs(rel: string): RepoPath {
  return must(parseRepoPath(`/repo/${rel}`));
}

/** Rewrite ports whose methods answer `Unsupported` unless overridden. */
export function fakePorts(
  over: {
    readonly merge?: Partial<RewritePorts['merge']>;
    readonly rebase?: Partial<RewritePorts['rebase']>;
    readonly cherryPick?: Partial<RewritePorts['cherryPick']>;
    readonly sequencer?: Partial<RewritePorts['sequencer']>;
    readonly conflicts?: Partial<RewritePorts['conflicts']>;
    readonly mergeTool?: RewritePorts['mergeTool'];
  } = {},
): RewritePorts {
  const unsupported = () => Promise.resolve(err(fakeError('Unsupported')));
  const port = <T extends object>(names: readonly string[], o: Partial<T> | undefined): T => {
    const out: Record<string, unknown> = {};
    for (const n of names) out[n] = unsupported;
    // The port's methods all return `AsyncResult`; overrides keep their own types.
    return { ...out, ...o } as T;
  };
  return {
    merge: port(['merge', 'preview'], over.merge),
    rebase: port(['start'], over.rebase),
    cherryPick: port(['pick'], over.cherryPick),
    sequencer: port(['state', 'continue', 'skip', 'abort'], over.sequencer),
    conflicts: port(['list', 'stages', 'takeSide', 'markResolved'], over.conflicts),
    ...(over.mergeTool === undefined ? {} : { mergeTool: over.mergeTool }),
  };
}

/** `Oid` and `RefName` from plain strings (test data). */
export const brand = {
  oid: (s: string): Oid => must(parseOid(s)),
  ref: (s: string): RefName => must(parseRefName(s)),
};
