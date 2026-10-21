/**
 * Unit-test world of the remote services: a `FakeGit` repository (refs, objects, index, worktree)
 * with configuration, upstreams and ancestry, plus a fake `RemotePort` whose remotes are maps of
 * refs over the same object store. The real pipeline (registry, executor, snapshots, journal)
 * runs on top, so handlers, undo and redo are exercised end to end without git.
 */
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import {
  unsafeRefName,
  type ConfigEntry,
  type Oid,
  type Ref,
  type RepositoryInfo,
} from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';
import {
  AppError,
  createResultStream,
  err,
  ok,
  secret,
  type AsyncResult,
  type ErrorCode,
  type ErrorDetails,
  type Result,
} from '@git-averse/kernel';
import type { BranchPort, CommitLogPort, ConfigPort, GitEngine, RefsPort } from '@git-averse/ports';
import { FakeClock, InMemoryDocumentStore } from '@git-averse/testing';

import { FakeGit, fakeRoot } from '../../commands/__fixtures__/fake-git.js';
import { UndoBackupStrategy } from '../../commands/backup.js';
import { CommandExecutor } from '../../commands/executor.js';
import { UndoJournal } from '../../commands/journal.js';
import { CommandRegistry } from '../../commands/registry.js';
import { SnapshotStore } from '../../commands/snapshot-store.js';
import type { OpEvents } from '../../commands/types.js';
import type {
  AskpassHandler,
  AskpassSession,
  AskpassStarterPort,
  CloneOptions,
  CloneResult,
  FetchOptions,
  FetchResult,
  LsRemoteResult,
  NetworkOperation,
  NetworkOptions,
  ProgressEvent,
  PullIntegrationOutcome,
  PullMergePort,
  PullRebasePort,
  PushOptions,
  PushRefUpdate,
  PushResult,
  RefChange,
  Remote,
  RemotePort,
} from '../ports.js';
import { createRemoteServices, type RemoteServices } from '../remote-services.js';

/** One fake remote: its URLs and its refs (heads and tags), sharing the local object store. */
export interface FakeRemote {
  url: string;
  pushUrls: string[];
  fetch: string[];
  noTags: boolean;
  readonly refs: Map<string, Oid>;
}

/** A recorded call of the fake remote port. */
export interface RemoteCall {
  readonly method: string;
  readonly args: readonly unknown[];
  readonly options?: NetworkOptions | undefined;
}

function appError(code: ErrorCode, details: ErrorDetails = {}): AppError {
  return AppError.create({ code, message: { key: `fake.${code}`, fallback: code }, details });
}

/** A finished network operation over `work` (events are delivered once it completes). */
export function fakeOperation<R>(
  work: (signal: AbortSignal, emit: (e: ProgressEvent) => void) => Promise<Result<R>>,
  external?: AbortSignal,
): NetworkOperation<R> {
  const controller = new AbortController();
  const onExternal = (): void => {
    controller.abort(external?.reason);
  };
  if (external?.aborted === true) controller.abort(external.reason);
  else external?.addEventListener('abort', onExternal, { once: true });
  const events: ProgressEvent[] = [];
  const result = work(controller.signal, (e) => events.push(e)).finally(() => {
    external?.removeEventListener('abort', onExternal);
  });
  const stream = createResultStream<ProgressEvent>(async (push) => {
    const r = await result;
    for (const e of events) await push(e);
    return r.ok ? ok({ count: events.length, partial: false }) : r;
  });
  return Object.assign(stream, {
    result,
    cancel: () => {
      controller.abort();
      stream.cancel();
    },
  });
}

/** The fake port's answer to a cancelled operation. */
function aborted(): Result<never> {
  return err(AppError.cancelled());
}

/** Options of {@link RemoteWorld}. */
export interface RemoteWorldOptions {
  readonly remotes?: readonly string[];
}

/**
 * The world. `local` is the repository; `remotes` the remote side. Helpers build commits on
 * either side; `failNext(method, code)` scripts a failure of the fake port.
 */
export class RemoteWorld {
  readonly local = new FakeGit();
  readonly remotes = new Map<string, FakeRemote>();
  readonly config: ConfigEntry[] = [];
  /** Upstream of local branches: branch ref → `{ remote, merge }` (`remote` may be `.`). */
  readonly upstreams = new Map<string, { remote: string; merge: string }>();
  readonly calls: RemoteCall[] = [];
  readonly #failures = new Map<string, { code: ErrorCode; details: ErrorDetails }[]>();
  /** When set, network operations wait for it before doing anything. */
  hold: Promise<void> | undefined;
  /** Progress events every fetch emits. */
  progress: ProgressEvent[] = [
    {
      kind: 'progress',
      source: 'local',
      phase: 'receiving',
      title: 'Receiving objects',
      current: 1,
      total: 2,
      percent: 50,
      bytes: null,
      bytesPerSecond: null,
      done: false,
    },
    { kind: 'message', source: 'remote', text: 'remote: hello' },
  ];
  readonly engine: GitEngine;
  readonly port: RemotePort;

  constructor(o: RemoteWorldOptions = {}) {
    for (const name of o.remotes ?? ['origin']) this.addRemote(name);
    this.engine = this.#engine();
    this.port = this.#port();
  }

  get info(): RepositoryInfo {
    return this.local.info;
  }

  addRemote(name: string, url = `https://example.test/${name}.git`): FakeRemote {
    const r: FakeRemote = {
      url,
      pushUrls: [],
      fetch: [`+refs/heads/*:refs/remotes/${name}/*`],
      noTags: false,
      refs: new Map(),
    };
    this.remotes.set(name, r);
    this.setConfig(`remote.${name}.url`, url);
    return r;
  }

  failNext(method: string, code: ErrorCode, details: ErrorDetails = {}): void {
    const list = this.#failures.get(method) ?? [];
    list.push({ code, details });
    this.#failures.set(method, list);
  }

  #fail(method: string): Result<never> | undefined {
    const list = this.#failures.get(method);
    const f = list?.shift();
    return f === undefined ? undefined : err(appError(f.code, f.details));
  }

  // --- configuration -------------------------------------------------------------------------

  getConfig(key: string): string | null {
    const k = key.toLowerCase();
    let v: string | null = null;
    for (const e of this.config) if (e.key.toLowerCase() === k) v = e.value;
    return v;
  }

  setConfig(key: string, value: string): void {
    this.unsetConfig(key);
    this.config.push({ key, value, scope: 'local', origin: 'file:.git/config' });
  }

  unsetConfig(key: string): void {
    const k = key.toLowerCase();
    for (let i = this.config.length - 1; i >= 0; i--) {
      if (this.config[i]?.key.toLowerCase() === k) this.config.splice(i, 1);
    }
  }

  // --- history helpers ------------------------------------------------------------------------

  /** A commit with `parents` (default: none), not on any ref. */
  commit(
    parents: readonly Oid[] = [],
    files: Readonly<Record<string, string>> = {},
    msg = 'c',
  ): Oid {
    const entries = Object.entries(files).map(([path, content]) => ({
      path: path as never,
      oid: this.local.putBlob(content),
      mode: '100644',
      type: 'blob' as const,
    }));
    const tree = this.local.putTree(entries);
    return this.local.putCommit(tree, parents, msg);
  }

  /** Whether `a` is an ancestor of (or equal to) `b` in the object store. */
  isAncestor(a: Oid, b: Oid): boolean {
    const seen = new Set<string>();
    const stack = [b];
    while (stack.length > 0) {
      const x = stack.pop();
      if (x === undefined || seen.has(x)) continue;
      if (x === a) return true;
      seen.add(x);
      const obj = this.local.objects.get(x);
      if (obj?.type === 'commit') stack.push(...obj.parents);
    }
    return false;
  }

  /** Sets up `main` checked out at a commit with an upstream `origin/main` at the same commit. */
  tracked(branch = 'main', remote = 'origin'): Oid {
    const c = this.local.commitFiles({ 'a.txt': 'a\n' }, 'base');
    this.remotes.get(remote)?.refs.set(`refs/heads/${branch}`, c);
    this.local.refs.set(`refs/remotes/${remote}/${branch}`, c);
    this.upstreams.set(`refs/heads/${branch}`, { remote, merge: `refs/heads/${branch}` });
    return c;
  }

  // --- engine ---------------------------------------------------------------------------------

  #engine(): GitEngine {
    const base = this.local.engine;
    const refs: RefsPort = {
      ...base.refs,
      list: async (repo, opts, o) => {
        const listed = await base.refs.list(repo, opts, o);
        if (!listed.ok) return listed;
        return ok(
          listed.value.map((r): Ref => {
            const up = this.upstreams.get(r.name);
            if (up === undefined) return r;
            const upstream =
              up.remote === '.'
                ? up.merge
                : `refs/remotes/${up.remote}/${up.merge.slice('refs/heads/'.length)}`;
            return { ...r, upstream: unsafeRefName(upstream), upstreamRemote: up.remote };
          }),
        );
      },
    };
    const log: CommitLogPort = {
      ...base.log,
      isAncestor: (_repo, a, b) => {
        const failed = this.#fail('log.isAncestor');
        if (failed !== undefined) return Promise.resolve(failed);
        const ra = this.#resolve(a);
        const rb = this.#resolve(b);
        if (ra === undefined || rb === undefined) {
          return Promise.resolve(err(appError('UnknownRevision')));
        }
        return Promise.resolve(ok(this.isAncestor(ra, rb)));
      },
    };
    const config: ConfigPort = {
      list: () => {
        const failed = this.#fail('config.list');
        return Promise.resolve(failed ?? ok(this.config.slice()));
      },
      get: (_repo, key) => {
        const failed = this.#fail('config.get');
        return Promise.resolve(failed ?? ok(this.getConfig(key)));
      },
      set: (_repo, key, value) => {
        const failed = this.#fail('config.set');
        if (failed !== undefined) return Promise.resolve(failed);
        this.setConfig(key, value);
        return Promise.resolve(ok(undefined));
      },
      unset: (_repo, key) => {
        this.unsetConfig(key);
        return Promise.resolve(ok(undefined));
      },
    };
    const branch: BranchPort = {
      ...base.branch!,
      setUpstream: (_repo, opts) => {
        const failed = this.#fail('branch.setUpstream');
        if (failed !== undefined) return Promise.resolve(failed);
        if (opts.upstream === null) this.upstreams.delete(opts.branch);
        else {
          const m = /^refs\/remotes\/([^/]+)\/(.+)$/.exec(opts.upstream);
          if (m?.[1] === undefined || m[2] === undefined) {
            return Promise.resolve(err(appError('InvalidArgument')));
          }
          this.upstreams.set(opts.branch, { remote: m[1], merge: `refs/heads/${m[2]}` });
        }
        return Promise.resolve(ok(undefined));
      },
    };
    return { ...base, refs, log, config, branch };
  }

  #resolve(rev: string): Oid | undefined {
    if (this.local.objects.has(rev)) return rev as Oid;
    return this.local.refs.get(rev);
  }

  // --- remote port ----------------------------------------------------------------------------

  #record(method: string, args: readonly unknown[], options?: NetworkOptions): void {
    this.calls.push({ method, args, ...(options === undefined ? {} : { options }) });
  }

  remoteRecord(name: string): Remote {
    const r = this.remotes.get(name);
    return {
      name,
      fetchUrl: r?.url ?? null,
      pushUrls: r?.pushUrls.slice() ?? [],
      fetchRefspecs: r?.fetch.slice() ?? [],
      credentialsInUrl: r !== undefined && /:\/\/[^/]*@/.test(r.url),
    };
  }

  /** Copies remote refs into tracking refs and tags (with prune); returns the changes. */
  fetchNow(names: readonly string[], prune: boolean): RefChange[] {
    const before = new Map(this.local.refs);
    for (const name of names) {
      const r = this.remotes.get(name);
      if (r === undefined) continue;
      const prefix = `refs/remotes/${name}/`;
      const seen = new Set<string>();
      for (const [ref, oid] of r.refs) {
        if (ref.startsWith('refs/heads/')) {
          const local = `${prefix}${ref.slice('refs/heads/'.length)}`;
          seen.add(local);
          this.local.refs.set(local, oid);
        } else if (ref.startsWith('refs/tags/') && !r.noTags && !this.local.refs.has(ref)) {
          this.local.refs.set(ref, oid);
        }
      }
      if (prune) {
        for (const ref of [...this.local.refs.keys()]) {
          if (ref.startsWith(prefix) && !seen.has(ref)) this.local.refs.delete(ref);
        }
      }
    }
    const changes: RefChange[] = [];
    const names2 = new Set([...before.keys(), ...this.local.refs.keys()]);
    for (const ref of [...names2].sort()) {
      const from = before.get(ref) ?? null;
      const to = this.local.refs.get(ref) ?? null;
      if (from === to) continue;
      changes.push({
        ref,
        kind: from === null ? 'created' : to === null ? 'deleted' : 'updated',
        from,
        to,
      });
    }
    return changes;
  }

  async #held(signal: AbortSignal): Promise<Result<never> | undefined> {
    if (this.hold === undefined) return undefined;
    const hold = this.hold;
    const abort = new Promise<'aborted'>((resolve) => {
      if (signal.aborted) resolve('aborted');
      signal.addEventListener(
        'abort',
        () => {
          resolve('aborted');
        },
        { once: true },
      );
    });
    const first = await Promise.race([hold.then(() => 'go' as const), abort]);
    return first === 'aborted' ? aborted() : undefined;
  }

  #port(): RemotePort {
    const notFound = (name: string): Result<never> => err(appError('NotFound', { name }));
    return {
      list: () => {
        const failed = this.#fail('list');
        if (failed !== undefined) return Promise.resolve(failed);
        return Promise.resolve(ok([...this.remotes.keys()].map((n) => this.remoteRecord(n))));
      },
      add: (_repo, opts) => {
        this.#record('add', [opts]);
        const failed = this.#fail('add');
        if (failed !== undefined) return Promise.resolve(failed);
        if (this.remotes.has(opts.name))
          return Promise.resolve(err(appError('PreconditionFailed')));
        const r = this.addRemote(opts.name, opts.url);
        r.noTags = opts.noTags === true;
        if (r.noTags) this.setConfig(`remote.${opts.name}.tagopt`, '--no-tags');
        return Promise.resolve(ok(this.remoteRecord(opts.name)));
      },
      remove: (_repo, name) => {
        this.#record('remove', [name]);
        const failed = this.#fail('remove');
        if (failed !== undefined) return Promise.resolve(failed);
        if (!this.remotes.delete(name)) return Promise.resolve(notFound(name));
        for (const ref of [...this.local.refs.keys()]) {
          if (ref.startsWith(`refs/remotes/${name}/`)) this.local.refs.delete(ref);
        }
        for (const [b, up] of [...this.upstreams]) if (up.remote === name) this.upstreams.delete(b);
        for (const e of this.config.slice()) {
          if (e.key.startsWith(`remote.${name}.`)) this.unsetConfig(e.key);
        }
        return Promise.resolve(ok(undefined));
      },
      rename: (_repo, from, to) => {
        this.#record('rename', [from, to]);
        const r = this.remotes.get(from);
        if (r === undefined) return Promise.resolve(notFound(from));
        this.remotes.delete(from);
        this.remotes.set(to, r);
        for (const [ref, oid] of [...this.local.refs]) {
          if (ref.startsWith(`refs/remotes/${from}/`)) {
            this.local.refs.delete(ref);
            this.local.refs.set(
              `refs/remotes/${to}/${ref.slice(`refs/remotes/${from}/`.length)}`,
              oid,
            );
          }
        }
        for (const up of this.upstreams.values()) if (up.remote === from) up.remote = to;
        for (const e of this.config) {
          if (e.key.startsWith(`remote.${from}.`)) {
            Object.assign(e, { key: `remote.${to}.${e.key.slice(`remote.${from}.`.length)}` });
          }
        }
        return Promise.resolve(ok(this.remoteRecord(to)));
      },
      setUrl: (_repo, name, url, opts) => {
        this.#record('setUrl', [name, url, opts]);
        const failed = this.#fail('setUrl');
        if (failed !== undefined) return Promise.resolve(failed);
        const r = this.remotes.get(name);
        if (r === undefined) return Promise.resolve(notFound(name));
        if (opts?.push === true) {
          r.pushUrls[0] = url;
          this.setConfig(`remote.${name}.pushurl`, url);
        } else {
          r.url = url;
          this.setConfig(`remote.${name}.url`, url);
        }
        return Promise.resolve(ok(this.remoteRecord(name)));
      },
      lsRemote: (_repo, remoteOrUrl, o) => {
        this.#record('lsRemote', [remoteOrUrl], o);
        const failed = this.#fail('lsRemote');
        if (failed !== undefined) return Promise.resolve(failed);
        const r = this.remotes.get(remoteOrUrl);
        const out: LsRemoteResult = {
          refs: [...(r?.refs ?? new Map<string, Oid>())].map(([name, oid]) => ({ name, oid })),
          head: null,
        };
        return Promise.resolve(ok(out));
      },
      fetch: (_repo, opts: FetchOptions, o) => {
        this.#record('fetch', [opts], o);
        return fakeOperation<FetchResult>(async (signal, emit) => {
          const held = await this.#held(signal);
          if (held !== undefined) return held;
          if (signal.aborted) return aborted();
          const failed = this.#fail('fetch');
          if (failed !== undefined) return failed;
          for (const e of this.progress) emit(e);
          const names = opts.remotes === 'all' ? [...this.remotes.keys()] : opts.remotes;
          for (const n of names) if (!this.remotes.has(n)) return notFound(n);
          const prune = opts.prune ?? this.getConfig('fetch.prune') === 'true';
          return ok({ updates: this.fetchNow(names, prune) });
        }, o?.signal);
      },
      push: (_repo, opts: PushOptions, o) => {
        this.#record('push', [opts], o);
        return fakeOperation<PushResult>(async (signal) => {
          const held = await this.#held(signal);
          if (held !== undefined) return held;
          if (signal.aborted) return aborted();
          const failed = this.#fail('push');
          if (failed !== undefined) return failed;
          return this.#push(opts);
        }, o?.signal);
      },
      clone: (url: string, dest: string, opts: CloneOptions = {}, o?: NetworkOptions) => {
        this.#record('clone', [url, dest, opts], o);
        return fakeOperation<CloneResult>(async (signal, emit) => {
          const held = await this.#held(signal);
          if (held !== undefined) return held;
          if (signal.aborted) return aborted();
          const failed = this.#fail('clone');
          if (failed !== undefined) return failed;
          for (const e of this.progress) emit(e);
          return ok({
            path: dest as never,
            kinds: opts.depth === undefined ? ['full'] : ['shallow'],
          });
        }, o?.signal);
      },
      lfsStatus: () => Promise.resolve(ok({ installed: true, tracked: false, patterns: [] })),
    };
  }

  #push(opts: PushOptions): Result<PushResult> {
    const r = this.remotes.get(opts.remote);
    if (r === undefined) return err(appError('NotFound'));
    const updates: PushRefUpdate[] = [];
    if (opts.tags === true) {
      for (const [ref, oid] of this.local.refs) {
        if (!ref.startsWith('refs/tags/')) continue;
        const had = r.refs.has(ref);
        r.refs.set(ref, oid);
        updates.push({ src: ref, dst: ref, status: had ? 'upToDate' : 'created', summary: '' });
      }
    }
    for (const spec of opts.refspecs) {
      if (opts.delete === true) {
        if (!r.refs.delete(spec)) {
          return err(appError('NotFound', { ref: spec }));
        }
        const tracking = spec.startsWith('refs/heads/')
          ? `refs/remotes/${opts.remote}/${spec.slice('refs/heads/'.length)}`
          : undefined;
        if (tracking !== undefined) this.local.refs.delete(tracking);
        updates.push({ src: null, dst: spec, status: 'deleted', summary: '[deleted]' });
        continue;
      }
      const [src = '', dst = ''] = spec.split(':');
      const oid = this.local.refs.get(src);
      if (oid === undefined) return err(appError('UnknownRevision', { ref: src }));
      const current = r.refs.get(dst);
      const lease = Array.isArray(opts.forceWithLease)
        ? (opts.forceWithLease as readonly { ref: string; expect?: Oid | null }[]).find(
            (l) => l.ref === dst,
          )
        : undefined;
      if (lease?.expect !== undefined && (current ?? null) !== lease.expect) {
        const update: PushRefUpdate = {
          src,
          dst,
          status: 'rejected',
          summary: '[rejected]',
          rejection: 'staleInfo',
          reason: 'stale info',
        };
        return err(appError('StaleInfo', { updates: [update] }));
      }
      const ff = current === undefined || this.isAncestor(current, oid);
      if (!ff && opts.forceWithLease === undefined) {
        const update: PushRefUpdate = {
          src,
          dst,
          status: 'rejected',
          summary: '[rejected]',
          rejection: 'fetchFirst',
          reason: 'fetch first',
        };
        return err(appError('NonFastForward', { updates: [update] }));
      }
      r.refs.set(dst, oid);
      if (dst.startsWith('refs/heads/')) {
        this.local.refs.set(`refs/remotes/${opts.remote}/${dst.slice('refs/heads/'.length)}`, oid);
      }
      if (opts.setUpstream === true && src.startsWith('refs/heads/')) {
        this.upstreams.set(src, { remote: opts.remote, merge: dst });
      }
      updates.push({
        src,
        dst,
        status: current === undefined ? 'created' : ff ? 'fastForward' : 'forced',
        summary: '',
      });
    }
    return ok({ updates });
  }
}

/** A recording askpass starter that runs `script` against each handler it is given. */
export class FakeAskpass implements AskpassStarterPort {
  readonly handlers: AskpassHandler[] = [];
  released = 0;
  failStart: ErrorCode | undefined;

  start(handler: AskpassHandler): AsyncResult<AskpassSession> {
    if (this.failStart !== undefined) return Promise.resolve(err(appError(this.failStart)));
    this.handlers.push(handler);
    return Promise.resolve(
      ok({
        env: { GIT_ASKPASS: '/fake/askpass' },
        pending: 0,
        release: () => {
          this.released++;
        },
      }),
    );
  }

  /** Asks the most recent handler, as git would. */
  ask(
    request: Parameters<AskpassHandler>[0],
    signal?: Parameters<AskpassHandler>[1]['signal'],
  ): ReturnType<AskpassHandler> {
    const h = this.handlers[this.handlers.length - 1];
    if (h === undefined) throw new Error('no askpass session');
    return h(request, { signal: signal ?? new AbortController().signal });
  }
}

/** Scripted merge/rebase ports for pulls. */
export function integrationPorts(world: RemoteWorld) {
  const calls: { kind: 'merge' | 'rebase'; opts: unknown }[] = [];
  let next: PullIntegrationOutcome | AppError | undefined;
  const respond = (
    kind: 'merge' | 'rebase',
    opts: unknown,
    source: string,
  ): Result<PullIntegrationOutcome> => {
    calls.push({ kind, opts });
    if (next instanceof Error || (next !== undefined && 'code' in next)) {
      const e = next as AppError;
      next = undefined;
      return err(e);
    }
    const scripted = next;
    next = undefined;
    if (scripted !== undefined) return ok(scripted);
    // Default: a merge commit on top of HEAD and the upstream.
    const head = world.local.headOid();
    const up = world.local.refs.get(source) ?? (source as Oid);
    const merged = world.commit(head === undefined ? [up] : [head, up], {}, kind);
    if (world.local.head.kind === 'branch') world.local.refs.set(world.local.head.ref, merged);
    return ok({ status: kind === 'merge' ? 'merged' : 'completed', head: merged });
  };
  return {
    calls,
    script(o: PullIntegrationOutcome | AppError): void {
      next = o;
    },
    merge: {
      merge: (_repo: RepositoryInfo, opts: { readonly source: string; readonly ff: string }) =>
        Promise.resolve(respond('merge', opts, opts.source)),
    },
    rebase: {
      start: (_repo: RepositoryInfo, opts: { readonly upstream?: string }) =>
        Promise.resolve(respond('rebase', opts, opts.upstream ?? '')),
    },
  };
}

/** The pipeline over a world. */
export interface WorldHarness {
  readonly world: RemoteWorld;
  readonly session: TestSession;
  readonly registry: CommandRegistry;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly clock: FakeClock;
  readonly events: [keyof OpEvents, unknown][];
  undo(): ReturnType<UndoJournal['undo']>;
  redo(): ReturnType<UndoJournal['redo']>;
  dispose(): Promise<void>;
}

/** Builds the pipeline (real registry, executor, snapshots, journal) over `world`. */
export async function worldHarness(world = new RemoteWorld()): Promise<WorldHarness> {
  const clock = new FakeClock();
  const store = new InMemoryDocumentStore();
  const repo = {
    path: fakeRoot,
    state: () => Promise.resolve(world.local.observable()),
    dispose: () => Promise.resolve(),
  };
  // createTestSession reads `path` (discovery) and `state()` of the repository only.
  const session = await createTestSession({
    engine: world.engine,
    repo: repo as unknown as Repo,
    fs: world.local.fs,
    store,
    clock,
  });
  const registry = new CommandRegistry();
  const snapshots = new SnapshotStore(clock, { backup: new UndoBackupStrategy(world.local.fs) });
  const journal = new UndoJournal(store, clock, world.local.fs, { logger: session.logger });
  const executor = new CommandExecutor({
    registry,
    journal,
    snapshots,
    clock,
    logger: session.logger,
    metrics: session.metrics,
    fs: world.local.fs,
  });
  const events: [keyof OpEvents, unknown][] = [];
  for (const k of [
    'op.started',
    'op.output',
    'op.progress',
    'op.finished',
    'journal.changed',
  ] as const) {
    executor.events.on(k, (e) => events.push([k, e]));
  }
  return {
    world,
    session,
    registry,
    executor,
    journal,
    clock,
    events,
    undo: () => journal.undo(session, executor),
    redo: () => journal.redo(session, executor),
    dispose: () => session.dispose(),
  };
}

/** A fake secret for tests (obviously not real). */
export const fakeToken = secret('fake-token-000');

/** Remote services over a world harness, with the handlers registered. */
export function servicesOf(
  h: WorldHarness,
  o: {
    readonly askpass?: AskpassStarterPort;
    readonly merge?: PullMergePort;
    readonly rebase?: PullRebasePort;
    readonly credentialTimeoutMs?: number;
  } = {},
): RemoteServices {
  const s = createRemoteServices({
    executor: h.executor,
    remote: h.world.port,
    clock: h.clock,
    logger: h.session.logger,
    fs: h.world.local.fs,
    ...o,
  });
  for (const handler of s.handlers) h.registry.register(handler);
  return s;
}

/** Unwraps an Ok result (throws with the error code otherwise; tests only). */
export function value<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** The error code of an Err result (throws for Ok; tests only). */
export function codeOf(r: Result<unknown>): string {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error.code;
}
